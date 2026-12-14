# MaxShot

MaxShot is a Rust and GTK 4 screenshot tool for Wayland. Select a region across multiple monitors, add arrows or notes, and copy or save the result as a PNG.

## Install on Fedora or Ubuntu

Use Fedora Workstation or Ubuntu Desktop 24.04 or later in a Wayland session. Clone the repository and run the installer as your regular user.

```sh
git clone https://github.com/enstergard/MaxShot.git
cd MaxShot
./scripts/install-local.sh
```

The installer uses `sudo` if system packages are missing. It installs or reuses a Rust toolchain, builds MaxShot from `Cargo.lock`, and adds it to your applications menu. The binary is installed at `~/.local/bin/maxshot`. If you already have the system dependencies, run `./scripts/install-local.sh --skip-system-deps`.

On the first launch in GNOME, grant the system screenshot request. With a saved per-app grant, MaxShot captures a single frame through Mutter and PipeWire without the GNOME screenshot flash. On older GNOME portal versions, MaxShot uses the screenshot portal when a per-app grant is unavailable. The system may flash during a portal capture. On supported Wayland compositors such as Sway, MaxShot uses `grim` when it is available.

## Capture and annotate

Launch MaxShot and drag over the part of the desktop you want to capture. The selection can cross monitor boundaries. Use the all-screens button or `Ctrl+A` to select the entire desktop. Select a new region to start with a clean set of annotations.

| Shortcut | Action |
| --- | --- |
| `S` / `Ctrl+A` | Select a new region / select all monitors |
| `A` / `P` / `R` | Arrow / pencil / rectangle |
| `M` / `T` | Marker / text |
| `Ctrl+Z` / `Ctrl+Shift+Z` | Undo / redo |
| `Ctrl+C` or `Enter` | Copy the PNG |
| `Ctrl+S` | Save the PNG |
| `Esc` | Close the capture |

Use the color swatches on the toolbar and the mouse wheel over the canvas to adjust line width. To add text, press `T`, click inside the selection, type, and press `Enter`.

Capture and editing run locally. On GNOME, launches from the application menu wait briefly for the menu to close. If the compositor provides no persistent clipboard storage, MaxShot keeps the copied image available in the background until the clipboard changes.

```sh
~/.local/bin/maxshot                    # Select a region
~/.local/bin/maxshot --full             # Open the editor with all monitors selected
~/.local/bin/maxshot --full desktop.png # Save all monitors directly to a new file
~/.local/bin/maxshot --open desktop.png # Annotate an existing PNG
```

## Bind Print Screen in GNOME

1. Open **Settings → Keyboard → View and Customize Shortcuts → Screenshots**. Remove `Print Screen` from GNOME's interactive screenshot shortcut.
2. Add a **Custom Shortcut** with the full path to MaxShot, such as `/home/alex/.local/bin/maxshot`.
3. Assign `Print Screen` to the new shortcut. For full-desktop capture, add `--full` to a separate shortcut.
