# Copyright 2026 Desider Project
# Distributed under the terms of the GNU General Public License v2

EAPI=8

inherit acct-user

DESCRIPTION="User account for the Desider Display Manager greeter"
ACCT_USER_ID=-1
ACCT_USER_GROUPS=( desider )
ACCT_USER_HOME=/var/lib/desider
ACCT_USER_HOME_PERMS=0700
ACCT_USER_SHELL=/sbin/nologin

acct-user_add_deps
