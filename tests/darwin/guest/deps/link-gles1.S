// SPDX-License-Identifier: GPL-3.0-only
// Link-only declaration; execution traps.
.macro stub name
.global \name
.type \name, %function
\name:
 brk #0
.endm
.text
stub glMatrixMode
stub glLoadIdentity
stub glOrthof
stub glClearColor
stub glClear
stub glGetFloatv
stub glGetError
stub glGetString
