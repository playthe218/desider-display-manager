# Gentoo overlay for desider-display-manager

This directory is a minimal Portage overlay containing desider-display-manager-0.2.1.

## Usage

Clone this repository and register its `packaging/gentoo` directory as an
overlay in `/etc/portage/repos.conf/`:

```ini
[desider-display-manager]
location = /path/to/desider-display-manager/packaging/gentoo
masters = gentoo
auto-sync = no
```

This package depends on `dev-libs/libdesider`; add the
`libdesider` repository overlay as well before emerging it.

Because the ebuild is keyworded `~amd64`, accept it first, for example:

```bash
echo "x11-misc/desider-display-manager ~amd64" >> /etc/portage/package.accept_keywords/desider
```

Then emerge the package:

```bash
emerge -a x11-misc/desider-display-manager
```

The ebuild builds offline from the GitHub tag archive and crates listed in the
`Manifest`, using Gentoo's `cargo.eclass`.
