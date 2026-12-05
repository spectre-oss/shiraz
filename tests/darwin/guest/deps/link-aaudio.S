// SPDX-License-Identifier: GPL-3.0-only
// Link-only declaration; execution traps.
.macro stub name
.global \name
.type \name, %function
\name:
 brk #0
.endm
.text
stub AAudio_createStreamBuilder
stub AAudio_convertResultToText
stub AAudioStreamBuilder_setSampleRate
stub AAudioStreamBuilder_setChannelCount
stub AAudioStreamBuilder_setFormat
stub AAudioStreamBuilder_setDirection
stub AAudioStreamBuilder_setDataCallback
stub AAudioStreamBuilder_openStream
stub AAudioStreamBuilder_delete
stub AAudioStream_getSampleRate
stub AAudioStream_getChannelCount
stub AAudioStream_requestStart
stub AAudioStream_getTimestamp
stub AAudioStream_requestStop
stub AAudioStream_close
