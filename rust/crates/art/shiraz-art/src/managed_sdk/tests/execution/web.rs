// SPDX-License-Identifier: GPL-3.0-only
//! No network permission, files or JavaScript interface. Exercise the
//! framework's real history list and response decoder on standalone ART.
pub(super) const PROBE: &str = r#".class public Landroid/webkit/ShirazWebChecks;
.super Landroid/content/ContextWrapper;

.method public constructor <init>()V
.locals 1
const/4 v0, 0x0
invoke-direct {p0, v0}, Landroid/content/ContextWrapper;-><init>(Landroid/content/Context;)V
return-void
.end method

.method public getResources()Landroid/content/res/Resources;
.locals 1
invoke-static {}, Landroid/content/res/Resources;->getSystem()Landroid/content/res/Resources;
move-result-object v0
return-object v0
.end method

.method public getTheme()Landroid/content/res/Resources$Theme;
.locals 1
invoke-virtual {p0}, Landroid/webkit/ShirazWebChecks;->getResources()Landroid/content/res/Resources;
move-result-object v0
invoke-virtual {v0}, Landroid/content/res/Resources;->newTheme()Landroid/content/res/Resources$Theme;
move-result-object v0
return-object v0
.end method

.method public checkSelfPermission(Ljava/lang/String;)I
.locals 1
const/4 v0, -0x1
return v0
.end method

.method public static run()V
.locals 7
const-string v0, "https://example.test/a%2Fb.jpg"
const/4 v1, 0x0
const-string v2, "image/png"
invoke-static {v0, v1, v2}, Landroid/webkit/URLUtil;->guessFileName(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;
move-result-object v3
const-string v4, "b.png"
invoke-virtual {v4, v3}, Ljava/lang/String;->equals(Ljava/lang/Object;)Z
move-result v3
if-eqz v3, :fail
invoke-static {}, Landroid/os/Looper;->prepareMainLooper()V
new-instance v5, Landroid/webkit/ShirazWebChecks;
invoke-direct {v5}, Landroid/webkit/ShirazWebChecks;-><init>()V
new-instance v2, Landroid/webkit/WebView;
invoke-direct {v2, v5}, Landroid/webkit/WebView;-><init>(Landroid/content/Context;)V
invoke-virtual {v2}, Landroid/webkit/WebView;->getSettings()Landroid/webkit/WebSettings;
move-result-object v3
invoke-virtual {v3}, Landroid/webkit/WebSettings;->getBlockNetworkLoads()Z
move-result v4
if-eqz v4, :fail
:start
invoke-virtual {v3, v1}, Landroid/webkit/WebSettings;->setBlockNetworkLoads(Z)V
:end
goto :fail
.catch Ljava/lang/SecurityException; {:start .. :end} :denied
:denied
move-exception v4
const/16 v4, 0x54
invoke-virtual {v3, v4}, Landroid/webkit/WebSettings;->setDefaultFontSize(I)V
invoke-virtual {v3}, Landroid/webkit/WebSettings;->getDefaultFontSize()I
move-result v4
const/16 v6, 0x48
if-ne v4, v6, :fail
const-string v3, "one"
const-string v4, "text/plain"
invoke-virtual {v2, v3, v4, v1}, Landroid/webkit/WebView;->loadData(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V
const-string v3, "two"
invoke-virtual {v2, v3, v4, v1}, Landroid/webkit/WebView;->loadData(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V
const/4 v3, -0x1
invoke-virtual {v2, v3}, Landroid/webkit/WebView;->goBackOrForward(I)V
new-instance v3, Landroid/os/Bundle;
invoke-direct {v3}, Landroid/os/Bundle;-><init>()V
invoke-virtual {v2, v3}, Landroid/webkit/WebView;->saveState(Landroid/os/Bundle;)Landroid/webkit/WebBackForwardList;
new-instance v4, Landroid/webkit/WebView;
invoke-direct {v4, v5}, Landroid/webkit/WebView;-><init>(Landroid/content/Context;)V
invoke-virtual {v4, v3}, Landroid/webkit/WebView;->restoreState(Landroid/os/Bundle;)Landroid/webkit/WebBackForwardList;
move-result-object v3
if-eqz v3, :fail
invoke-virtual {v4}, Landroid/webkit/WebView;->canGoForward()Z
move-result v3
if-eqz v3, :fail
new-instance v3, Landroid/webkit/ShirazPageLoad;
invoke-direct {v3, v2, v0, v1}, Landroid/webkit/ShirazPageLoad;-><init>(Landroid/webkit/WebView;Ljava/lang/String;Ljava/util/Map;)V
iget-boolean v4, v3, Landroid/webkit/ShirazPageLoad;->blocked:Z
if-eqz v4, :fail
const-string v4, "<title>Safe</title><p>visible</p><script>hidden</script>"
invoke-virtual {v4}, Ljava/lang/String;->getBytes()[B
move-result-object v4
new-instance v5, Ljava/io/ByteArrayInputStream;
invoke-direct {v5, v4}, Ljava/io/ByteArrayInputStream;-><init>([B)V
const-string v6, "text/html"
invoke-virtual {v3, v5, v6, v1}, Landroid/webkit/ShirazPageLoad;->shirazReadPage(Ljava/io/InputStream;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;
move-result-object v5
const-string v6, "visible"
invoke-virtual {v5, v6}, Ljava/lang/String;->contains(Ljava/lang/CharSequence;)Z
move-result v4
if-eqz v4, :fail
const-string v6, "hidden"
invoke-virtual {v5, v6}, Ljava/lang/String;->contains(Ljava/lang/CharSequence;)Z
move-result v4
if-nez v4, :fail
return-void
:fail
new-instance v0, Ljava/lang/AssertionError;
invoke-direct {v0}, Ljava/lang/AssertionError;-><init>()V
throw v0
.end method
"#;
