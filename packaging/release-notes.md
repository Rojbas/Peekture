Capture your screen, point at what matters, hide what doesn't.

## Which file?

| System | File |
|---|---|
| **Windows**, installer | `…-windows-x64-setup.exe`, needs no administrator rights |
| **Windows**, installer as MSI | `…-windows-x64.msi`, installs the same |
| **Windows**, portable | `…-windows-x64-portable.zip` |
| **macOS** (Apple chip) | `…-macos-arm64-portable.zip` |
| **Linux** | `…-linux-x64-portable.zip` |

Unpack a zip and start `peekture` for the Editor, or `peekture-capture` for the tray
icon and the capture shortcuts.

## First start

- **Windows** may warn about an unknown publisher: **More info**, then **Run anyway**.
- **macOS:** run `xattr -dr com.apple.quarantine` on the unpacked folder once, and allow
  screen recording when asked.
- **Linux:** made on Ubuntu 24.04, for a distribution as new. Should a program not start, add the
  libraries it uses: `sudo apt install libgtk-3-0t64 libpipewire-0.3-0t64 libxkbcommon-x11-0 libayatana-appindicator3-1`.
  With Wayland, let a shortcut of your desktop run `peekture-capture --capture`.
