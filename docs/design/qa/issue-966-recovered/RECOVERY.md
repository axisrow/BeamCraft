# Recovered historical #966 QA sources — not an implementation

Original files are preserved byte-for-byte from the completed Codex artifact. Historical native UI was built from b1079d72db1b3f273862469e5c2d833146ef9318; engine/CLI from dc361cb910d7aa9c662d0330d943d863ed172e35. Recorded result: test_geometry and test_native_open_without_write passed (2 tests in 18.920 s). These tests check an unbound synthetic end plate and native opening without a model write. They do not prove haunch/stiffener editing, synchronized sides, ownership, or video parity. Proposed numeric inputs in the original README are not observed video settings. #966 remains open.

No generated model workspace, screenshots, logs or binary blobs are included. For a future authorized reproduction, use the historical checkout and dependencies described in README.md; run fixture.py from repository root to regenerate its temporary root/work and root/work.views.usda. In a separate disposable QA directory alongside test_966.py, recreate baseline/work from the generated work directory and baseline/work.views.usda from that generated sidecar before running the test. The synthetic fastener library is already tracked at assets/libraries/synthetic-fasteners.usda. The test only reads the workspace directory and writes a new screenshot in its own QA directory; do not run it in a tracked working tree. No rerun or current-head verification was performed for this recovery.

## How this directory stores them

This project tracks no Python file (the fork rule of #178, which the `No Python` check enforces), so the two scripts are kept under `.txt` names as **non-executable archival text**. Their bytes are exactly the archive's. They are **not tests of any suite**: no build, gate, tooling or product path compiles or runs them, and none runs Python. The names `fixture.py` and `test_966.py` above and in `README.md` are the archive's original names. This directory is history only; the real owner contract of this issue, its command and its Rust tests live elsewhere in this repository.

| Archive member | Stored in this directory as | SHA256 of the preserved bytes |
|---|---|---|
| `README.md` | `README.md`, unchanged | `41ae36a531dc3e6ec3369bc70aa62a184809e7b7fb8b91b8c550421e4c9c973f` |
| `RECOVERY.md` | `RECOVERY.md`, with this section appended; the hash is of the original | `19e6d26aa3d54a7422f1a56666d09d4e7fbea15cd91967cd19c25499142e1dcb` |
| `fixture.py` | `fixture.py.txt`, bytes unchanged | `25ed7a94954316a9dde5c3155fe8c4a36eadfd5f367ed3a522f82f1ccba992ef` |
| `test_966.py` | `test_966.py.txt`, bytes unchanged | `2baa7d30aa02ead299d8525f70800a49c6d8ab6d0726b06c7ae4c39b23b2af38` |

The archive `BeamCraft-966-recovered-source.zip` has the SHA256 `0743493ac31f8a863661d605eb9c373767d650f58d82be2f7c6c7d49ffbcf45d` and exactly these four members; `unzip -t` reported no errors.
