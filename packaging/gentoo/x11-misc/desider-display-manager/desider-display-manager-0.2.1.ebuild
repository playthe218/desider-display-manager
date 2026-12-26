# Copyright 2026 Desider Project
# Distributed under the terms of the GNU General Public License v2

EAPI=8

CRATES="
	anyhow@1.0.102
	async-broadcast@0.7.2
	async-channel@2.5.0
	async-executor@1.14.0
	async-io@2.6.0
	async-lock@3.4.2
	async-process@2.5.0
	async-recursion@1.1.1
	async-signal@0.2.14
	async-task@4.7.1
	async-trait@0.1.89
	atomic-waker@1.1.2
	autocfg@1.5.0
	bitflags@2.11.1
	blocking@1.6.2
	bumpalo@3.20.2
	cairo-rs@0.20.12
	cairo-sys-rs@0.20.10
	cfg-expr@0.20.7
	cfg-if@1.0.4
	concurrent-queue@2.5.0
	crossbeam-utils@0.8.21
	endi@1.1.1
	enumflags2@0.7.12
	enumflags2_derive@0.7.12
	equivalent@1.0.2
	errno@0.3.14
	event-listener@5.4.1
	event-listener-strategy@0.5.4
	fastrand@2.4.1
	field-offset@0.3.6
	foldhash@0.1.5
	futures-channel@0.3.32
	futures-core@0.3.32
	futures-executor@0.3.32
	futures-io@0.3.32
	futures-lite@2.6.1
	futures-macro@0.3.32
	futures-task@0.3.32
	futures-util@0.3.32
	gdk-pixbuf@0.20.10
	gdk-pixbuf-sys@0.20.10
	gdk4@0.9.6
	gdk4-sys@0.9.6
	getrandom@0.4.2
	gio@0.20.12
	gio-sys@0.20.10
	glib@0.20.12
	glib-macros@0.20.12
	glib-sys@0.20.10
	gobject-sys@0.20.10
	graphene-rs@0.20.10
	graphene-sys@0.20.10
	gsk4@0.9.6
	gsk4-sys@0.9.6
	gtk4@0.9.7
	gtk4-macros@0.9.5
	gtk4-sys@0.9.6
	hashbrown@0.15.5
	hashbrown@0.17.0
	heck@0.5.0
	hermit-abi@0.5.2
	hex@0.4.3
	id-arena@2.3.0
	indexmap@2.14.0
	itoa@1.0.18
	js-sys@0.3.97
	leb128fmt@0.1.0
	libc@0.2.186
	linux-raw-sys@0.12.1
	log@0.4.29
	memchr@2.8.0
	memoffset@0.9.1
	once_cell@1.21.4
	ordered-stream@0.2.0
	pango@0.20.12
	pango-sys@0.20.10
	parking@2.2.1
	pin-project-lite@0.2.17
	piper@0.2.5
	pkg-config@0.3.33
	polling@3.11.0
	prettyplease@0.2.37
	proc-macro-crate@3.5.0
	proc-macro2@1.0.106
	quote@1.0.45
	r-efi@6.0.0
	rustc_version@0.4.1
	rustix@1.1.4
	rustversion@1.0.22
	semver@1.0.28
	serde@1.0.228
	serde_core@1.0.228
	serde_derive@1.0.228
	serde_json@1.0.149
	serde_repr@0.1.20
	serde_spanned@1.1.1
	signal-hook-registry@1.4.8
	slab@0.4.12
	smallvec@1.15.1
	syn@2.0.117
	system-deps@7.0.8
	target-lexicon@0.13.3
	tempfile@3.27.0
	toml@1.1.2+spec-1.1.0
	toml_datetime@1.1.1+spec-1.1.0
	toml_edit@0.25.11+spec-1.1.0
	toml_parser@1.1.2+spec-1.1.0
	toml_writer@1.1.1+spec-1.1.0
	tracing@0.1.44
	tracing-attributes@0.1.31
	tracing-core@0.1.36
	uds_windows@1.2.1
	unicode-ident@1.0.24
	unicode-xid@0.2.6
	uuid@1.23.1
	version-compare@0.2.1
	wasip2@1.0.3+wasi-0.2.9
	wasip3@0.4.0+wasi-0.3.0-rc-2026-01-06
	wasm-bindgen@0.2.120
	wasm-bindgen-macro@0.2.120
	wasm-bindgen-macro-support@0.2.120
	wasm-bindgen-shared@0.2.120
	wasm-encoder@0.244.0
	wasm-metadata@0.244.0
	wasmparser@0.244.0
	windows-link@0.2.1
	windows-sys@0.59.0
	windows-sys@0.61.2
	windows-targets@0.52.6
	windows_aarch64_gnullvm@0.52.6
	windows_aarch64_msvc@0.52.6
	windows_i686_gnu@0.52.6
	windows_i686_gnullvm@0.52.6
	windows_i686_msvc@0.52.6
	windows_x86_64_gnu@0.52.6
	windows_x86_64_gnullvm@0.52.6
	windows_x86_64_msvc@0.52.6
	winnow@1.0.2
	wit-bindgen@0.51.0
	wit-bindgen@0.57.1
	wit-bindgen-core@0.51.0
	wit-bindgen-rust@0.51.0
	wit-bindgen-rust-macro@0.51.0
	wit-component@0.244.0
	wit-parser@0.244.0
	zbus@5.15.0
	zbus_macros@5.15.0
	zbus_names@4.3.2
	zeroize@1.9.2
	zmij@1.0.21
	zvariant@5.10.1
	zvariant_derive@5.10.1
	zvariant_utils@3.3.1
"

inherit cargo multilib pam tmpfiles

DESCRIPTION="Display manager and greeter for the Desider desktop"
HOMEPAGE="https://github.com/playthe218/desider-display-manager"
LIBDESIDER_PV="0.2.1"

SRC_URI="
	https://github.com/playthe218/desider-display-manager/archive/refs/tags/v${PV}.tar.gz -> ${P}.tar.gz
	https://github.com/playthe218/libdesider/archive/refs/tags/v${LIBDESIDER_PV}.tar.gz -> libdesider-${LIBDESIDER_PV}.tar.gz
	${CARGO_CRATE_URIS}
"
S="${WORKDIR}/desider-display-manager-${PV}"

LICENSE="GPL-3+"
SLOT="0"
KEYWORDS="~amd64"
IUSE=""

RUSTFLAGS="${RUSTFLAGS:+${RUSTFLAGS} }-C prefer-dynamic -C lto=off"

RDEPEND="
	acct-group/desider
	acct-user/desider
	>=dev-libs/libdesider-${LIBDESIDER_PV}
	dev-libs/weston[kiosk]
	gui-libs/gtk:4
	media-fonts/noto-cjk
	sys-apps/dbus
	media-libs/mesa
	sys-apps/systemd[pam]
	sys-libs/pam
	x11-themes/adwaita-icon-theme
"
DEPEND="${RDEPEND}"
BDEPEND="${RUST_DEPEND} virtual/pkgconfig"

src_prepare() {
	default
	ln -s "${WORKDIR}/libdesider-${LIBDESIDER_PV}" "${WORKDIR}/libdesider" || die
	cp -a "${WORKDIR}/libdesider-${LIBDESIDER_PV}/.cargo" "${S}/.cargo" || die
}
src_configure() {
	cargo_src_configure
}

src_compile() {
	export DDM_VERSION="${PV}"
	cargo_src_compile --locked

	$(tc-getCC) ${CFLAGS} ${LDFLAGS} -fPIC -shared -Wall -Wextra \
		-o "${T}/pam_desider_clear.so" \
		"${S}/pam/pam_desider_clear.c" -lpam || die
}

_rust_test_env() {
	local tdir rustlib
	tdir="$(cargo_target_dir)"
	[[ ${tdir} == /* ]] || tdir="${S}/${tdir}"
	rustlib="$("${RUSTC}" --print target-libdir)" || die
	export LD_LIBRARY_PATH="${tdir}/deps:${tdir}:${rustlib}${LD_LIBRARY_PATH:+:${LD_LIBRARY_PATH}}"
}

src_test() {
	export DDM_VERSION="${PV}"
	_rust_test_env
	cargo_src_test --locked
}

src_install() {
	dobin "$(cargo_target_dir)/desider-display-manager"
	dopammod "${T}/pam_desider_clear.so"
	# The daemon checks the Arch-style path even on multilib Gentoo.
	if [[ $(get_libdir) != lib ]]; then
		dosym "/$(get_libdir)/security/pam_desider_clear.so" \
			/usr/lib/security/pam_desider_clear.so
	fi

	insinto /etc/desider
	doins config/desider-display-manager.conf
	doins compositor/weston.ini

	insinto /etc/pam.d
	doins pam/desider-display-manager pam/desider-greeter \
		pam/desider-session pam/desider-session-x11

	insinto /usr/lib/systemd/system
	doins systemd/desider-display-manager.service

	insinto /usr/share/dbus-1/system.d
	doins dbus/io.github.playthe218.DisplayManager.conf

	insinto /usr/lib/sysusers.d
	doins sysusers.d/desider-display-manager.conf

	echo "d /var/lib/desider 0700 desider desider -" \
		> "${T}/desider-display-manager.conf" || die
	newtmpfiles "${T}/desider-display-manager.conf" \
		desider-display-manager.conf

	dodoc LICENSE README.md
}

pkg_postinst() {
	tmpfiles_process desider-display-manager.conf
}
