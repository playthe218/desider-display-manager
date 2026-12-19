# desider-display-manager

Display manager for the Desider desktop: greeter, session chooser and privileged backend.

## Features

- Rootless greeter with a separate privileged backend
- Session chooser for installed Wayland and X11 sessions
- PAM-based authentication shared with the greeter
- Power confirmation when other users are logged in
- Security lockout with faillock integration
- VT allocation and session handoff without a text-console flash

## Build

Requires Rust, GTK 4 and `libdesider` checked out next to this repository
(`../libdesider`):

```bash
cargo build --release
```

System configuration (PAM stacks, systemd unit, D-Bus policy, weston.ini) is
under `pam/`, `systemd/`, `dbus/`, `sysusers.d/`, `config/` and `compositor/`.

## Configuration

`/etc/desider/desider-display-manager.conf` supports:

- `BACKGROUND=` — custom greeter wallpaper path
- `BANNER_ENABLED=true|false` — show a banner at the top of the greeter
- `BANNER_TEXT=` — banner text (`\n` for a line break)
- `BANNER_IMAGE=` — optional banner image shown above the text
- `PASSWORD_ONLY=true|false` — only allow manual user name + password login
  (hides the account picker and disables automatic login)
- `AUTOLOGIN_USER=` / `AUTOLOGIN_SESSION=` — automatic login

## License

desider-display-manager is licensed under GPL-3.0-or-later. See [LICENSE](LICENSE).
