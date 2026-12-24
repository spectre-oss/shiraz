// SPDX-License-Identifier: GPL-3.0-only
//! Exercise public API dispatch without a window or a package database.
//! This fixture extends PackageManager so an accidental host lookup fails.
pub(super) const PROBE: &str = r#".class public Lshiraz/test/PlatformChecks;
.super Landroid/content/pm/PackageManager;

.method public constructor <init>()V
.locals 0
invoke-direct {p0}, Landroid/content/pm/PackageManager;-><init>()V
return-void
.end method

.method public static run(I)V
.locals 5
sget-object v0, Landroid/content/Intent;->EXTRA_CHOSEN_COMPONENT_INTENT_SENDER:Ljava/lang/String;
const-string v1, "android.intent.extra.CHOSEN_COMPONENT_INTENT_SENDER"
invoke-virtual {v1, v0}, Ljava/lang/String;->equals(Ljava/lang/Object;)Z
move-result v2
if-eqz v2, :fail
sget-wide v0, Landroid/content/pm/PackageManager;->MAXIMUM_VERIFICATION_TIMEOUT:J
const-wide/32 v2, 0x36ee80
cmp-long v4, v0, v2
if-nez v4, :fail
sget v0, Landroid/os/Build$VERSION_CODES;->CUR_DEVELOPMENT:I
const/16 v1, 0x2710
if-ne v0, v1, :fail
invoke-static {}, Lshiraz/test/PlatformChecks;->configuration()V
invoke-static {p0}, Lshiraz/test/PlatformChecks;->display(I)V
invoke-static {}, Lshiraz/test/PlatformChecks;->matching()V
new-instance v0, Lshiraz/test/PlatformChecks;
invoke-direct {v0}, Lshiraz/test/PlatformChecks;-><init>()V
const-string v1, "android.permission.CAMERA"
const/4 v2, 0x0
invoke-virtual {v0, v1, v2}, Landroid/content/pm/PackageManager;->getPermissionInfo(Ljava/lang/String;I)Landroid/content/pm/PermissionInfo;
move-result-object v3
iget v4, v3, Landroid/content/pm/PermissionInfo;->protectionLevel:I
and-int/lit8 v4, v4, 0xf
const/4 v3, 0x1
if-ne v4, v3, :fail
const/16 v0, 0x1e
if-lt p0, v0, :done
new-instance v0, Landroid/os/Vibrator;
invoke-direct {v0}, Landroid/os/Vibrator;-><init>()V
new-array v1, v3, [I
invoke-virtual {v0, v1}, Landroid/os/Vibrator;->areEffectsSupported([I)[I
move-result-object v3
aget v3, v3, v2
const/4 v4, 0x2
if-ne v3, v4, :fail
invoke-virtual {v0, v1}, Landroid/os/Vibrator;->areAllPrimitivesSupported([I)Z
move-result v3
if-nez v3, :fail
const/16 v0, 0x1f
if-lt p0, v0, :done
sget-object v0, Landroid/os/Build;->SKU:Ljava/lang/String;
const-string v1, "unknown"
invoke-virtual {v1, v0}, Ljava/lang/String;->equals(Ljava/lang/Object;)Z
move-result v0
if-eqz v0, :fail
new-instance v0, Landroid/net/wifi/WifiInfo$Builder;
invoke-direct {v0}, Landroid/net/wifi/WifiInfo$Builder;-><init>()V
invoke-virtual {v0}, Landroid/net/wifi/WifiInfo$Builder;->build()Landroid/net/wifi/WifiInfo;
move-result-object v0
const-wide/16 v1, 0x1
invoke-virtual {v0, v1, v2}, Landroid/net/wifi/WifiInfo;->makeCopy(J)Landroid/net/TransportInfo;
move-result-object v1
if-eq v1, v0, :fail
instance-of v0, v1, Landroid/net/wifi/WifiInfo;
if-eqz v0, :fail
:done
return-void
:fail
new-instance v0, Ljava/lang/AssertionError;
invoke-direct {v0}, Ljava/lang/AssertionError;-><init>()V
throw v0
.end method

.method private static configuration()V
.locals 5
new-instance v0, Landroid/content/res/Configuration;
invoke-direct {v0}, Landroid/content/res/Configuration;-><init>()V
const/16 v1, 0x9
iput v1, v0, Landroid/content/res/Configuration;->colorMode:I
new-instance v1, Landroid/content/res/Configuration;
invoke-direct {v1, v0}, Landroid/content/res/Configuration;-><init>(Landroid/content/res/Configuration;)V
invoke-virtual {v1}, Landroid/content/res/Configuration;->isScreenHdr()Z
move-result v2
if-eqz v2, :fail
new-instance v2, Landroid/content/res/Configuration;
invoke-direct {v2}, Landroid/content/res/Configuration;-><init>()V
const/4 v3, 0x2
iput v3, v2, Landroid/content/res/Configuration;->colorMode:I
invoke-virtual {v1, v2}, Landroid/content/res/Configuration;->diff(Landroid/content/res/Configuration;)I
move-result v3
const/16 v4, 0x4000
if-ne v3, v4, :fail
invoke-virtual {v1, v2}, Landroid/content/res/Configuration;->updateFrom(Landroid/content/res/Configuration;)I
move-result v3
if-ne v3, v4, :fail
iget v3, v1, Landroid/content/res/Configuration;->colorMode:I
const/16 v4, 0xa
if-ne v3, v4, :fail
invoke-interface {v1, v0}, Ljava/lang/Comparable;->compareTo(Ljava/lang/Object;)I
move-result v3
if-lez v3, :fail
invoke-virtual {v1}, Landroid/content/res/Configuration;->setToDefaults()V
iget v3, v1, Landroid/content/res/Configuration;->colorMode:I
if-nez v3, :fail
return-void
:fail
new-instance v0, Ljava/lang/AssertionError;
invoke-direct {v0}, Ljava/lang/AssertionError;-><init>()V
throw v0
.end method

.method private static matching()V
.locals 5
const-string v0, "de-DE,zh-TW,zh-CN"
invoke-static {v0}, Landroid/os/LocaleList;->forLanguageTags(Ljava/lang/String;)Landroid/os/LocaleList;
move-result-object v0
const/4 v1, 0x1
new-array v1, v1, [Ljava/lang/String;
const/4 v2, 0x0
const-string v3, "zh-Hans"
aput-object v3, v1, v2
invoke-virtual {v0, v1}, Landroid/os/LocaleList;->getFirstMatch([Ljava/lang/String;)Ljava/util/Locale;
move-result-object v1
const/4 v2, 0x2
invoke-virtual {v0, v2}, Landroid/os/LocaleList;->get(I)Ljava/util/Locale;
move-result-object v0
if-ne v0, v1, :fail
sget-object v0, Landroid/util/Patterns;->WEB_URL:Ljava/util/regex/Pattern;
const-string v1, "https://example.com/a"
invoke-virtual {v0, v1}, Ljava/util/regex/Pattern;->matcher(Ljava/lang/CharSequence;)Ljava/util/regex/Matcher;
move-result-object v0
invoke-virtual {v0}, Ljava/util/regex/Matcher;->matches()Z
move-result v1
if-eqz v1, :fail
sget-object v0, Landroid/text/util/Linkify;->sUrlMatchFilter:Landroid/text/util/Linkify$MatchFilter;
const-string v1, "f@a.com"
const/4 v2, 0x2
const/4 v3, 0x7
invoke-interface {v0, v1, v2, v3}, Landroid/text/util/Linkify$MatchFilter;->acceptMatch(Ljava/lang/CharSequence;II)Z
move-result v0
if-nez v0, :fail
return-void
:fail
new-instance v0, Ljava/lang/AssertionError;
invoke-direct {v0}, Ljava/lang/AssertionError;-><init>()V
throw v0
.end method

.method private static display(I)V
.locals 6
invoke-static {}, Landroid/os/Parcel;->obtain()Landroid/os/Parcel;
move-result-object v0
const/4 v1, 0x1
invoke-virtual {v0, v1}, Landroid/os/Parcel;->writeInt(I)V
const/16 v1, 0x168
invoke-virtual {v0, v1}, Landroid/os/Parcel;->writeInt(I)V
const/16 v1, 0x280
invoke-virtual {v0, v1}, Landroid/os/Parcel;->writeInt(I)V
const v1, 0x42700000
invoke-virtual {v0, v1}, Landroid/os/Parcel;->writeFloat(F)V
const/4 v1, 0x0
const/16 v2, 0x1f
if-lt p0, v2, :read
invoke-virtual {v0, v1}, Landroid/os/Parcel;->writeInt(I)V
:read
invoke-virtual {v0, v1}, Landroid/os/Parcel;->setDataPosition(I)V
sget-object v2, Landroid/view/Display$Mode;->CREATOR:Landroid/os/Parcelable$Creator;
invoke-interface {v2, v0}, Landroid/os/Parcelable$Creator;->createFromParcel(Landroid/os/Parcel;)Ljava/lang/Object;
move-result-object v3
check-cast v3, Landroid/view/Display$Mode;
invoke-virtual {v3}, Landroid/view/Display$Mode;->getPhysicalWidth()I
move-result v4
const/16 v5, 0x168
if-ne v4, v5, :fail
invoke-virtual {v0, v1}, Landroid/os/Parcel;->setDataPosition(I)V
invoke-virtual {v3, v0, v1}, Landroid/view/Display$Mode;->writeToParcel(Landroid/os/Parcel;I)V
invoke-virtual {v0, v1}, Landroid/os/Parcel;->setDataPosition(I)V
invoke-interface {v2, v0}, Landroid/os/Parcelable$Creator;->createFromParcel(Landroid/os/Parcel;)Ljava/lang/Object;
move-result-object v4
invoke-virtual {v3, v4}, Landroid/view/Display$Mode;->equals(Ljava/lang/Object;)Z
move-result v4
if-eqz v4, :fail
invoke-virtual {v0}, Landroid/os/Parcel;->dataAvail()I
move-result v4
if-nez v4, :fail
invoke-virtual {v0, v1}, Landroid/os/Parcel;->setDataPosition(I)V
invoke-virtual {v0, v1}, Landroid/os/Parcel;->writeInt(I)V
invoke-virtual {v0, v1}, Landroid/os/Parcel;->setDataPosition(I)V
:begin
invoke-interface {v2, v0}, Landroid/os/Parcelable$Creator;->createFromParcel(Landroid/os/Parcel;)Ljava/lang/Object;
:end
.catch Landroid/os/BadParcelableException; {:begin .. :end} :caught
:fail
new-instance v0, Ljava/lang/AssertionError;
invoke-direct {v0}, Ljava/lang/AssertionError;-><init>()V
throw v0
:caught
move-exception v1
invoke-virtual {v0}, Landroid/os/Parcel;->recycle()V
return-void
.end method
"#;
