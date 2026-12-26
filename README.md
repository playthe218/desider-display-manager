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

The session helper's PAM module is C and must be built and installed
separately (the Arch package does this automatically):

```bash
cc -fPIC -shared -O2 -Wall -Wextra \
  -o pam_desider_clear.so pam/pam_desider_clear.c -lpam
sudo install -Dm755 pam_desider_clear.so /usr/lib/security/pam_desider_clear.so
```

System configuration (PAM stacks, systemd unit, D-Bus policy, weston.ini) is
under `pam/`, `systemd/`, `dbus/`, `sysusers.d/`, `config/` and `compositor/`.

To build the Arch package from this repository (requires `libdesider` checked
out at `../libdesider`):

```bash
cd packaging/arch && makepkg -f
```

## Configuration

`/etc/desider/desider-display-manager.conf` supports:

- `Background=` — custom greeter wallpaper path
- `BannerText="..."` — text shown as a banner at the top of the greeter; the
  value must be quoted, and the banner is hidden when the line is commented out
- `DisableUserList=true|false` — hide the account picker so login requires a
  user name and password, and disable automatic login
- `AutologinUser=` / `AutologinSession=` — automatic login
- `UidMin=` / `UidMax=` — inclusive UID range shown in the greeter and
  accepted by the backend (default `1000` to `4294967295`; shells named
  `nologin` or `false` are rejected)

## Localisation

The greeter UI supports Chinese and English.  It selects Chinese for `zh*`
values in `LC_ALL`, `LC_MESSAGES`, `LANGUAGE` or `LANG`; every other locale
(including an unset or unsupported locale) falls back to English.

## License

desider-display-manager is licensed under GPL-3.0-or-later. See [LICENSE](LICENSE).
