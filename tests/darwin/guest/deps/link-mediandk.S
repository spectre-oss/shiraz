// SPDX-License-Identifier: GPL-3.0-only
// Link-only declaration; execution traps.
.macro stub name
.global \name
.type \name, %function
\name:
 brk #0
.endm
.text
stub AMediaFormat_new
stub AMediaFormat_delete
stub AMediaFormat_setString
stub AMediaFormat_setInt32
stub AMediaFormat_setInt64
stub AMediaFormat_getString
stub AMediaFormat_getInt32
stub AMediaFormat_getInt64
stub AMediaFormat_copy
stub AMediaFormat_toString
stub AImageReader_new
stub AImageReader_getWidth
stub AImageReader_getHeight
stub AImageReader_getMaxImages
stub AImageReader_setImageListener
stub AImageReader_delete
stub AMediaExtractor_new
stub AMediaExtractor_delete
stub AMediaCrypto_isCryptoSchemeSupported
stub AMediaCodec_createDecoderByType
