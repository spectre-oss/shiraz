// SPDX-License-Identifier: GPL-3.0-only
.text
.macro procfs_trap name
.global \name
.type \name,%function
\name:
    brk #0
.size \name,.-\name
.endm
procfs_trap memfd_create
procfs_trap readlinkat
