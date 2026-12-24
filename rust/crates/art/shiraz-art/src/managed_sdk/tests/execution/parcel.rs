// SPDX-License-Identifier: GPL-3.0-only
//! Guest-side regression cases. Exercise Creator through its erased API,
//! and guard against interpreting a general Parcelable inside a persistable.

pub(super) const PROBE: &str = r#".class public Lshiraz/test/ParcelChecks;
.super Ljava/lang/Object;

.method public static run(I)V
.locals 7
invoke-static {}, Landroid/os/Parcel;->obtain()Landroid/os/Parcel;
move-result-object v0
invoke-static {v0}, Lshiraz/test/ParcelChecks;->rejectTag(Landroid/os/Parcel;)V
const/4 v1, 0x0
invoke-virtual {v0, v1}, Landroid/os/Parcel;->setDataSize(I)V
invoke-virtual {v0, v1}, Landroid/os/Parcel;->setDataPosition(I)V
const/4 v2, 0x1
new-array v3, v2, [C
const v4, 0xfffe
aput-char v4, v3, v1
invoke-virtual {v0, v3}, Landroid/os/Parcel;->writeCharArray([C)V
const-string v2, "key"
invoke-virtual {v0, v2}, Landroid/os/Parcel;->writeString(Ljava/lang/String;)V
new-instance v5, Landroid/os/PersistableBundle;
invoke-direct {v5}, Landroid/os/PersistableBundle;-><init>()V
invoke-virtual {v5, v2, v4}, Landroid/os/BaseBundle;->putInt(Ljava/lang/String;I)V
new-instance v6, Landroid/os/PersistableBundle;
invoke-direct {v6}, Landroid/os/PersistableBundle;-><init>()V
invoke-virtual {v6, v2, v5}, Landroid/os/PersistableBundle;->putPersistableBundle(Ljava/lang/String;Landroid/os/PersistableBundle;)V
invoke-virtual {v0, v6}, Landroid/os/Parcel;->writePersistableBundle(Landroid/os/PersistableBundle;)V
const/16 v6, 0x400
invoke-virtual {v0, v6}, Landroid/os/Parcel;->setDataCapacity(I)V
invoke-virtual {v0, v1}, Landroid/os/Parcel;->setDataPosition(I)V
invoke-virtual {v0}, Landroid/os/Parcel;->createCharArray()[C
move-result-object v6
invoke-static {v3, v6}, Ljava/util/Arrays;->equals([C[C)Z
move-result v6
if-eqz v6, :fail
sget-object v6, Landroid/os/Parcel;->STRING_CREATOR:Landroid/os/Parcelable$Creator;
invoke-interface {v6, v0}, Landroid/os/Parcelable$Creator;->createFromParcel(Landroid/os/Parcel;)Ljava/lang/Object;
move-result-object v6
invoke-virtual {v2, v6}, Ljava/lang/String;->equals(Ljava/lang/Object;)Z
move-result v6
if-eqz v6, :fail
invoke-virtual {v0}, Landroid/os/Parcel;->readPersistableBundle()Landroid/os/PersistableBundle;
move-result-object v6
invoke-virtual {v6, v2}, Landroid/os/PersistableBundle;->getPersistableBundle(Ljava/lang/String;)Landroid/os/PersistableBundle;
move-result-object v6
if-eq v6, v5, :fail
invoke-virtual {v6, v2}, Landroid/os/BaseBundle;->getInt(Ljava/lang/String;)I
move-result v6
if-ne v4, v6, :fail
invoke-virtual {v0}, Landroid/os/Parcel;->dataAvail()I
move-result v6
if-nez v6, :fail
const/16 v2, 0x1e
if-lt p0, v2, :done
invoke-static {v0, p0}, Lshiraz/test/ParcelChecks;->geometry(Landroid/os/Parcel;I)V
invoke-static {}, Lshiraz/test/ParcelChecks;->streams()V
:done
invoke-virtual {v0}, Landroid/os/Parcel;->recycle()V
return-void
:fail
new-instance v0, Ljava/lang/AssertionError;
invoke-direct {v0}, Ljava/lang/AssertionError;-><init>()V
throw v0
.end method

.method private static streams()V
.locals 6
const-string v0, "<bundle><int-array name='a' num='1'><item value='-3'/></int-array><string name='s'>&lt;&amp;</string></bundle>"
invoke-static {v0}, Lshiraz/test/ParcelChecks;->parse(Ljava/lang/String;)Landroid/os/PersistableBundle;
move-result-object v0
new-instance v1, Ljava/io/ByteArrayOutputStream;
invoke-direct {v1}, Ljava/io/ByteArrayOutputStream;-><init>()V
invoke-virtual {v0, v1}, Landroid/os/PersistableBundle;->writeToStream(Ljava/io/OutputStream;)V
invoke-virtual {v1}, Ljava/io/ByteArrayOutputStream;->toByteArray()[B
move-result-object v2
new-instance v3, Ljava/io/ByteArrayInputStream;
invoke-direct {v3, v2}, Ljava/io/ByteArrayInputStream;-><init>([B)V
invoke-static {v3}, Landroid/os/PersistableBundle;->readFromStream(Ljava/io/InputStream;)Landroid/os/PersistableBundle;
move-result-object v3
const-string v1, "a"
invoke-virtual {v3, v1}, Landroid/os/BaseBundle;->getIntArray(Ljava/lang/String;)[I
move-result-object v1
const/4 v2, 0x0
aget v4, v1, v2
const/4 v5, -0x3
if-ne v4, v5, :fail
const-string v1, "s"
invoke-virtual {v3, v1}, Landroid/os/BaseBundle;->getString(Ljava/lang/String;)Ljava/lang/String;
move-result-object v1
const-string v2, "<&"
invoke-virtual {v2, v1}, Ljava/lang/String;->equals(Ljava/lang/Object;)Z
move-result v2
if-eqz v2, :fail
const-string v1, "<bundle><long-array name='k' num='2147483647'/></bundle>"
invoke-static {v1}, Lshiraz/test/ParcelChecks;->rejectXml(Ljava/lang/String;)V
const-string v1, "<bundle><int name='k' value='bad'/></bundle>"
invoke-static {v1}, Lshiraz/test/ParcelChecks;->rejectXml(Ljava/lang/String;)V
const-string v1, "<!DOCTYPE bundle><bundle/>"
invoke-static {v1}, Lshiraz/test/ParcelChecks;->rejectXml(Ljava/lang/String;)V
return-void
:fail
new-instance v0, Ljava/lang/AssertionError;
invoke-direct {v0}, Ljava/lang/AssertionError;-><init>()V
throw v0
.end method

.method private static parse(Ljava/lang/String;)Landroid/os/PersistableBundle;
.locals 2
const-string v0, "UTF-8"
invoke-virtual {p0, v0}, Ljava/lang/String;->getBytes(Ljava/lang/String;)[B
move-result-object v0
new-instance v1, Ljava/io/ByteArrayInputStream;
invoke-direct {v1, v0}, Ljava/io/ByteArrayInputStream;-><init>([B)V
invoke-static {v1}, Landroid/os/PersistableBundle;->readFromStream(Ljava/io/InputStream;)Landroid/os/PersistableBundle;
move-result-object v1
return-object v1
.end method

.method private static rejectXml(Ljava/lang/String;)V
.locals 1
:begin
invoke-static {p0}, Lshiraz/test/ParcelChecks;->parse(Ljava/lang/String;)Landroid/os/PersistableBundle;
:end
.catch Ljava/io/IOException; {:begin .. :end} :caught
new-instance v0, Ljava/lang/AssertionError;
invoke-direct {v0}, Ljava/lang/AssertionError;-><init>()V
throw v0
:caught
move-exception v0
return-void
.end method

.method private static rejectTag(Landroid/os/Parcel;)V
.locals 3
const/4 v0, 0x1
invoke-virtual {p0, v0}, Landroid/os/Parcel;->writeInt(I)V
const-string v0, "inner"
invoke-virtual {p0, v0}, Landroid/os/Parcel;->writeString(Ljava/lang/String;)V
const/16 v0, 0x11
invoke-virtual {p0, v0}, Landroid/os/Parcel;->writeInt(I)V
invoke-virtual {p0}, Landroid/os/Parcel;->dataPosition()I
move-result v1
const-string v0, "java.lang.String"
invoke-virtual {p0, v0}, Landroid/os/Parcel;->writeString(Ljava/lang/String;)V
const/4 v0, 0x0
invoke-virtual {p0, v0}, Landroid/os/Parcel;->setDataPosition(I)V
:begin
invoke-virtual {p0}, Landroid/os/Parcel;->readPersistableBundle()Landroid/os/PersistableBundle;
:end
.catch Landroid/os/BadParcelableException; {:begin .. :end} :caught
goto :fail
:caught
move-exception v2
invoke-virtual {p0}, Landroid/os/Parcel;->dataPosition()I
move-result v0
if-ne v0, v1, :fail
return-void
:fail
new-instance v0, Ljava/lang/AssertionError;
invoke-direct {v0}, Ljava/lang/AssertionError;-><init>()V
throw v0
.end method

.method private static geometry(Landroid/os/Parcel;I)V
.locals 6
invoke-virtual {p0}, Landroid/os/Parcel;->dataPosition()I
move-result v0
const/4 v1, 0x0
const/16 v2, 0xfe
new-instance v3, Landroid/graphics/Rect;
invoke-direct {v3, v1, v1, v2, v2}, Landroid/graphics/Rect;-><init>(IIII)V
invoke-virtual {p0, v3}, Landroid/os/Parcel;->writeParcelableCreator(Landroid/os/Parcelable;)V
invoke-virtual {v3, p0, v1}, Landroid/graphics/Rect;->writeToParcel(Landroid/os/Parcel;I)V
invoke-virtual {p0, v0}, Landroid/os/Parcel;->setDataPosition(I)V
const/16 v2, 0x21
if-lt p1, v2, :legacy
const-class v4, Landroid/graphics/Rect;
invoke-virtual {p0, v1, v4}, Landroid/os/Parcel;->readParcelableCreator(Ljava/lang/ClassLoader;Ljava/lang/Class;)Landroid/os/Parcelable$Creator;
move-result-object v5
goto :check
:legacy
invoke-virtual {p0, v1}, Landroid/os/Parcel;->readParcelableCreator(Ljava/lang/ClassLoader;)Landroid/os/Parcelable$Creator;
move-result-object v5
:check
invoke-interface {v5, p0}, Landroid/os/Parcelable$Creator;->createFromParcel(Landroid/os/Parcel;)Ljava/lang/Object;
move-result-object v4
invoke-virtual {v3, v4}, Landroid/graphics/Rect;->equals(Ljava/lang/Object;)Z
move-result v4
if-eqz v4, :fail
invoke-virtual {p0}, Landroid/os/Parcel;->dataAvail()I
move-result v5
if-nez v5, :fail
return-void
:fail
new-instance v0, Ljava/lang/AssertionError;
invoke-direct {v0}, Ljava/lang/AssertionError;-><init>()V
throw v0
.end method
"#;
