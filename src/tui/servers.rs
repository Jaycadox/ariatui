//! Choosing which AriaTUI server the TUI manages: this machine's own daemon,
//! or another one.

use crossterm::event::{KeyCode, KeyEvent};

use super::{
    app::App,
    forms::FormKind,
    modal::{Modal, ModalState},
};
use crate::{
    api::{ApiError, Machine},
    servers::{Server, ServerBook},
};

/// Work the runtime does that isn't a request to the daemon on screen.
#[derive(Debug, Clone)]
pub enum ServerJob {
    /// Look for servers on the tailnet.
    Find,
    /// Ask an address who it is, then save and open it.
    Add {
        address: String,
        name: String,
    },
    /// Manage this server, or this machine's own daemon.
    Open(Option<Server>),
    Save(ServerBook),
}

#[derive(Debug, Default)]
pub struct ServerList {
    pub selected: usize,
    /// Servers on the tailnet that aren't saved yet; `None` while looking.
    pub found: Option<Vec<Machine>>,
}

/// One line of the dialog.
#[derive(Debug, Clone, PartialEq)]
pub enum ServerRow {
    ThisMachine,
    Saved(Server),
    Found(Server),
}

impl App {
    /// The server on screen; `None` is this machine's own daemon.
    pub fn server(&self) -> Option<&Server> {
        self.server.as_ref()
    }

    pub fn server_rows(&self, list: &ServerList) -> Vec<ServerRow> {
        let saved = self.servers.servers.iter().cloned().map(ServerRow::Saved);
        let found = list.found.iter().flatten().filter(|machine| {
            let known = &self.servers.servers;
            !known.iter().any(|s| s.device_id == machine.device_id)
        });
        std::iter::once(ServerRow::ThisMachine)
            .chain(saved)
            .chain(found.map(|machine| {
                ServerRow::Found(Server {
                    name: machine.name.clone(),
                    url: machine.url.clone(),
                    device_id: machine.device_id.clone(),
                })
            }))
            .collect()
    }

    pub(super) fn open_servers(&mut self) {
        self.open(Modal::Servers(ServerList::default()));
        self.server_jobs.push(ServerJob::Find);
    }

    pub fn take_server_jobs(&mut self) -> Vec<ServerJob> {
        std::mem::take(&mut self.server_jobs)
    }

    pub fn on_servers_found(&mut self, machines: Vec<Machine>) {
        if let Some(ModalState {
            modal: Modal::Servers(list),
            ..
        }) = &mut self.modal
        {
            list.found = Some(machines);
        }
    }

    /// An address answered, or didn't.
    pub fn on_server_identified(&mut self, result: Result<Server, ApiError>) {
        match result {
            Ok(server) => {
                self.modal = None;
                self.keep_and_open(server);
            }
            Err(error) => match &mut self.modal {
                Some(state) => {
                    state.busy = false;
                    state.error = Some(error.message);
                }
                None => self.error(error.message),
            },
        }
    }

    fn keep_and_open(&mut self, server: Server) {
        self.servers.add(server.clone());
        self.server_jobs.push(ServerJob::Save(self.servers.clone()));
        self.go_to(Some(server));
    }

    fn go_to(&mut self, server: Option<Server>) {
        self.modal = None;
        if self.server != server {
            self.server_jobs.push(ServerJob::Open(server));
        }
    }

    pub(super) fn servers_key(&mut self, key: KeyEvent) {
        let Some(ModalState {
            modal: Modal::Servers(list),
            ..
        }) = &self.modal
        else {
            return;
        };
        let rows = self.server_rows(list);
        let selected = list.selected.min(rows.len() - 1);
        let mut next = selected;
        match key.code {
            KeyCode::Esc | KeyCode::Char('q' | 'M') => self.modal = None,
            KeyCode::Down | KeyCode::Char('j') => next = (selected + 1) % rows.len(),
            KeyCode::Up | KeyCode::Char('k') => next = (selected + rows.len() - 1) % rows.len(),
            KeyCode::Char('a') => self.open_form(FormKind::AddServer),
            KeyCode::Char('x' | 'd') => {
                if let ServerRow::Saved(server) = &rows[selected] {
                    self.servers.remove(&server.name);
                    self.server_jobs.push(ServerJob::Save(self.servers.clone()));
                    if self.server.as_ref() == Some(server) {
                        self.go_to(None);
                    }
                }
            }
            KeyCode::Enter => match rows[selected].clone() {
                ServerRow::ThisMachine => self.go_to(None),
                ServerRow::Saved(server) => self.go_to(Some(server)),
                ServerRow::Found(server) => self.keep_and_open(server),
            },
            _ => {}
        }
        if let Some(ModalState {
            modal: Modal::Servers(list),
            ..
        }) = &mut self.modal
        {
            list.selected = next;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use crossterm::event::KeyModifiers;

    use super::*;

    fn press(app: &mut App, code: KeyCode) {
        app.servers_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    #[test]
    fn found_servers_are_saved_when_opened_and_can_be_removed() {
        let mut app = App::new(true, Instant::now());
        app.open_servers();
        assert!(matches!(app.take_server_jobs()[..], [ServerJob::Find]));
        app.on_servers_found(vec![Machine {
            name: "nas".into(),
            url: "http://nas:39123".into(),
            device_id: "1".into(),
            follows_this: false,
        }]);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        let jobs = app.take_server_jobs();
        assert!(
            matches!(&jobs[..], [ServerJob::Save(book), ServerJob::Open(Some(server))]
            if book.servers.len() == 1 && server.name == "nas")
        );
        app.switched(app.servers.servers.first().cloned(), Instant::now());
        assert_eq!(app.server().unwrap().name, "nas");

        app.open_servers();
        app.take_server_jobs();
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Char('x'));
        let jobs = app.take_server_jobs();
        assert!(
            matches!(&jobs[..], [ServerJob::Save(book), ServerJob::Open(None)]
            if book.servers.is_empty())
        );
    }
}
