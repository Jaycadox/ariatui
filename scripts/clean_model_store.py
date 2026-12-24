#!/usr/bin/env python3
"""Interactively remove the reviewed model files from /store/models."""

import argparse
from dataclasses import dataclass
import filecmp
from pathlib import Path
import stat
import struct
import sys


ROOT = Path("/store/models")
NEMOMIX_DUPLICATE = "bartowski/NemoMix-Unleashed-12B-Q4_K_M.gguf"
NEMOMIX_KEEP = "bartowski/NemoMix-Unleashed-12B-GGUF/NemoMix-Unleashed-12B-Q4_K_M.gguf"


@dataclass(frozen=True)
class Batch:
    name: str
    files: tuple[str, ...]
    incomplete: bool = False
    note: str = ""


def incomplete(name, *weights):
    files = tuple(path for weight in weights for path in (weight, weight + ".aria2"))
    return Batch(name, files, incomplete=True)


BATCHES = (
    incomplete("Laguna S 2.1 partial duplicate shard", "Laguna-S-2.1-UD-IQ4_XS-00002-of-00003.1.gguf"),
    incomplete("Qwen3.6 27B MTP partial duplicate", "Qwen3.6-27B-Q5_K_M-mtp.1.gguf"),
    incomplete(
        "Qwen3.8 Flash-Next GSQ-RCO partial download",
        "Qwen3.8-Flash-Next-GSQ-RCO-IQ3_S-00001-of-00002.gguf",
        "Qwen3.8-Flash-Next-GSQ-RCO-IQ3_S-00002-of-00002.gguf",
    ),
    incomplete("Qwen3.8 Flash-Next UD partial duplicate shard", "Qwen3.8-Flash-Next-UD-IQ3_XXS-00002-of-00003.1.gguf"),
    incomplete("Gemma 4 31B Heretic partial download", "gemma-4-31B-it-heretic.Q4_K_M.gguf"),
    incomplete("Gemma 4 31B Uncensored Heretic partial download", "gemma-4-31B-it-uncensored-heretic.IQ4_XS.gguf"),
    Batch("NemoMix loose duplicate", (NEMOMIX_DUPLICATE,), note=f"Keeping {ROOT / NEMOMIX_KEEP}."),
    Batch("GLM-4 32B", ("GLM-4-32B-0414-UD-Q6_K_XL.gguf",)),
    Batch("Qwen3.5 27B Q6", ("lmstudio-community/Qwen3.5-27B-UD-Q6_K_XL-GGUF/Qwen3.5-27B-UD-Q6_K_XL.gguf",)),
    Batch("Qwen3.6 27B Q4", ("qwen3.6-27b-q4_k_m.gguf",)),
    Batch("Qwen3.6 27B Q5 MTP", ("Qwen3.6-27B-Q5_K_M-mtp.gguf",)),
    Batch("Qwen3.6 35B-A3B", ("Qwen3.6-35B-A3B-UD-Q4_K_M.gguf",)),
    Batch("Devstral Small 2507", ("unsloth/Devstral-Small-2507-GGUF/Devstral-Small-2507-IQ4_NL.gguf",)),
    Batch(
        "Qwen3.6 27B Q5 used by local services",
        ("Qwen3.6-27B-Q5_K_M.gguf",),
        note=(
            "The audit found this path in claudeqwen120.service and llama-claude-server.service. "
            "Approve after migrating those services."
        ),
    ),
    Batch(
        "Gemma 3 27B and vision projector",
        (
            "lmstudio-community/gemma-3-27b-it-GGUF/gemma-3-27b-it-Q4_K_M.gguf",
            "lmstudio-community/gemma-3-27b-it-GGUF/mmproj-model-f16.gguf",
        ),
    ),
    Batch("Qwen2.5 Coder 14B", ("Qwen/Qwen2.5-Coder-14B-Instruct-GGUF/qwen2.5-coder-14b-instruct-q4_k_m.gguf",)),
    Batch("Qwen3 Coder 30B-A3B", ("unsloth/Qwen3-Coder-30B-A3B-Instruct-GGUF/Qwen3-Coder-30B-A3B-Instruct-Q6_K.gguf",)),
    Batch("GLM-4.5 Iceblink", ("bartowski/GLM-4.5-Iceblink-v2-106B-A12B-Q8_0-FFN-IQ4_XS-IQ3_S-IQ4_NL.gguf",)),
    Batch("Electranova 70B", ("mradermacher/Electranova-70B-v1.0-i1-GGUF/Electranova-70B-v1.0.i1-IQ4_XS.gguf",)),
    Batch("StrawberryLemonade 70B", (
        "bartowski/sophosympatheia_StrawberryLemonade-L3-70B-v1.0-GGUF/sophosympatheia_StrawberryLemonade-L3-70B-v1.0-IQ3_XS.gguf",
    )),
    Batch("Anubis 70B", ("bartowski/Anubis-70B-v1-GGUF/Anubis-70B-v1-IQ3_XXS.gguf",)),
    Batch("Valkyrie 49B", ("bartowski/TheDrummer_Valkyrie-49B-v2-GGUF/TheDrummer_Valkyrie-49B-v2-IQ4_XS.gguf",)),
    Batch("QwQ Snowdrop 32B", ("bartowski/trashpanda-org_QwQ-32B-Snowdrop-v0-GGUF/trashpanda-org_QwQ-32B-Snowdrop-v0-Q5_K_M.gguf",)),
    Batch("Qwopus3.5 27B", ("Qwopus3.5-27B-v3-Q6_K.gguf",)),
    Batch("QwQ ArliAI RpR 32B", ("bartowski/ArliAI_QwQ-32B-ArliAI-RpR-v1-GGUF/ArliAI_QwQ-32B-ArliAI-RpR-v1-Q4_K_S.gguf",)),
    Batch("Synthia S1 27B", ("mradermacher/Synthia-S1-27b-i1-GGUF/Synthia-S1-27b.i1-Q5_K_S.gguf",)),
    Batch("Hivemind Preview 32B", ("HivemindPreview-32B-IQ4_XS.gguf",)),
    Batch("Cydonia 24B", ("BeaverAI/Cydonia-24B-v2e-GGUF/Cydonia-24B-v2e-Q4_K_M.gguf",)),
)


def inspect(path):
    if path.parent.resolve() != path.parent:
        raise ValueError(f"symlinked parent directory for {path}")
    info = path.lstat()
    if not stat.S_ISREG(info.st_mode):
        raise ValueError(f"expected a regular file at {path}")
    return info


def signature(info):
    return info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns


def verify_incomplete(root, batch, files):
    for weight, sidecar in zip(batch.files[::2], batch.files[1::2]):
        model_path, sidecar_path = root / weight, root / sidecar
        if model_path not in files:
            continue
        if sidecar_path not in files:
            raise ValueError(f"download state is missing for {model_path}")
        with sidecar_path.open("rb") as handle:
            header = handle.read(34)
            if len(header) != 34 or header[:2] != b"\x00\x01":
                raise ValueError(f"unrecognized aria2 control file {sidecar_path}")
            piece_size, total, _, bitmap_size = struct.unpack_from(">IQQI", header, 10)
            if not piece_size or total != files[model_path].st_size:
                raise ValueError(f"download size does not match {model_path}")
            pieces = (total + piece_size - 1) // piece_size
            if bitmap_size != (pieces + 7) // 8:
                raise ValueError(f"invalid download state in {sidecar_path}")
            bitmap = handle.read(bitmap_size)
        if len(bitmap) != bitmap_size or sum(byte.bit_count() for byte in bitmap) >= pieces:
            raise ValueError(f"could not confirm an incomplete download for {model_path}")


def review(root, dry_run):
    if not root.is_dir() or root.resolve() != root:
        print(f"Expected a real model directory at {root}", file=sys.stderr)
        return 1
    if not dry_run and not sys.stdin.isatty():
        print("Run interactively in a terminal to approve each batch.", file=sys.stderr)
        return 1

    count = allocated = 0
    errors = False
    if dry_run:
        print("Dry run. Listing eligible files.")
    try:
        for number, batch in enumerate(BATCHES, start=1):
            print(f"\n[{number}/{len(BATCHES)}] {batch.name}")
            if batch.note:
                print(batch.note)
            try:
                files = {}
                for relative_path in batch.files:
                    path = root / relative_path
                    try:
                        info = inspect(path)
                    except FileNotFoundError:
                        print(f"  {path} (already absent)")
                        continue
                    files[path] = info
                    print(f"  {path} ({info.st_size:,} bytes)")
                if not files:
                    continue
                if batch.incomplete:
                    verify_incomplete(root, batch, files)
                if dry_run:
                    count += len(files)
                    allocated += sum(info.st_blocks * 512 for info in files.values() if info.st_nlink == 1)
                    continue

                answer = input("Delete these files? [y/N/q] ").strip().lower()
                while answer not in {"y", "yes", "", "n", "no", "q", "quit"}:
                    answer = input("Enter y to delete, n to skip, or q to quit: ").strip().lower()
                if answer in {"q", "quit"}:
                    break
                if answer not in {"y", "yes"}:
                    continue

                for path, original in files.items():
                    if signature(inspect(path)) != signature(original):
                        raise ValueError(f"file changed during review: {path}")
                if NEMOMIX_DUPLICATE in batch.files:
                    keep = root / NEMOMIX_KEEP
                    keep_before = inspect(keep)
                    print(f"Checking byte-for-byte against {keep}...", flush=True)
                    duplicate = root / NEMOMIX_DUPLICATE
                    if not filecmp.cmp(duplicate, keep, shallow=False):
                        raise ValueError("NemoMix copies differ")
                    if signature(inspect(keep)) != signature(keep_before):
                        raise ValueError("retained NemoMix copy changed during comparison")
                for path, original in files.items():
                    current = inspect(path)
                    if signature(current) != signature(original):
                        raise ValueError(f"file changed before removal: {path}")
                    path.unlink()
                    count += 1
                    if current.st_nlink == 1:
                        allocated += current.st_blocks * 512
                    print(f"Deleted {path}")
            except (OSError, ValueError) as error:
                print(f"Stopped this batch: {error}", file=sys.stderr, flush=True)
                errors = True
    except (EOFError, KeyboardInterrupt):
        print("\nStopped.")

    action = "Eligible" if dry_run else "Deleted"
    print(f"\n{action}: {count} files, {allocated / (1 << 30):.2f} GiB allocated.")
    return int(errors)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dry-run", action="store_true", help="list the deletion batches without prompting or deleting")
    raise SystemExit(review(ROOT, parser.parse_args().dry_run))
