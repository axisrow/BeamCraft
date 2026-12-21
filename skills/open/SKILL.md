---
name: open
description: Open a BeamCraft store in the native viewport app. Invoked only by the explicit /beamcraft:open: launching a desktop window is a side effect the model does not decide on its own.
disable-model-invocation: true
argument-hint: [store path]
---

# Open a BeamCraft store in the native viewport

Open the BeamCraft store named in the request. A store path is normally passed as the command
argument; if it is missing, ask for one before running anything.

1. Build the app if it is not built - the `model` skill's `reference/view.md` §3 shows the
   command; the CLI is built alongside, because the app finds it next to its own executable.
2. Launch the app in the background against the store exactly as §3 shows, with a log file.
3. Prove the launch with the real process: it is alive and the log is clean; quote what you
   captured. The window reloads the store's head by itself when the CLI commits to it; a manual
   reload is `R`. While the window is up the log stays empty. When the process ends, read its
   last stdout line: `window_closed` with `"by":"user"` means the user quit — never relaunch on
   your own and never guess; no line plus a panic or a non-zero exit code is a crash; no line
   with exit code 0 must not happen any more — report it as unknown and open an issue.
4. The picture itself is accepted by the owner's eyes: report that the window is up and wait
   for that confirmation.
