// SPDX-License-Identifier: GPL-3.0-only
//! Typed lookup for EGL adapter commands. No executable addresses are exposed.

macro_rules! commands {
    ($($id:ident => $name:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Command { $($id),+ }
        impl Command {
            pub fn lookup(name:&str)->Option<Self>{
                match name { $($name => Some(Self::$id),)+ _ => None }
            }
            pub fn name(self)->&'static str {
                match self { $(Self::$id=>$name,)+ }
            }
        }
    };
}

commands! {
    BindApi => "eglBindAPI",
    BindTexImage => "eglBindTexImage",
    ChooseConfig => "eglChooseConfig",
    ClientWaitSyncKhr => "eglClientWaitSyncKHR",
    CopyBuffers => "eglCopyBuffers",
    CreateContext => "eglCreateContext",
    CreateImageKhr => "eglCreateImageKHR",
    CreatePbufferFromClientBuffer => "eglCreatePbufferFromClientBuffer",
    CreatePbufferSurface => "eglCreatePbufferSurface",
    CreatePixmapSurface => "eglCreatePixmapSurface",
    CreateSyncKhr => "eglCreateSyncKHR",
    CreateWindowSurface => "eglCreateWindowSurface",
    DestroyContext => "eglDestroyContext",
    DestroyImageKhr => "eglDestroyImageKHR",
    DestroySurface => "eglDestroySurface",
    DestroySyncKhr => "eglDestroySyncKHR",
    GetConfigAttrib => "eglGetConfigAttrib",
    GetConfigs => "eglGetConfigs",
    GetCurrentContext => "eglGetCurrentContext",
    GetCurrentDisplay => "eglGetCurrentDisplay",
    GetCurrentSurface => "eglGetCurrentSurface",
    GetDisplay => "eglGetDisplay",
    GetError => "eglGetError",
    GetNativeClientBufferAndroid => "eglGetNativeClientBufferANDROID",
    GetProcAddress => "eglGetProcAddress",
    Initialize => "eglInitialize",
    MakeCurrent => "eglMakeCurrent",
    QueryApi => "eglQueryAPI",
    QueryContext => "eglQueryContext",
    QueryString => "eglQueryString",
    QuerySurface => "eglQuerySurface",
    ReleaseTexImage => "eglReleaseTexImage",
    ReleaseThread => "eglReleaseThread",
    SetDamageRegionKhr => "eglSetDamageRegionKHR",
    SurfaceAttrib => "eglSurfaceAttrib",
    SwapBuffers => "eglSwapBuffers",
    SwapBuffersWithDamageExt => "eglSwapBuffersWithDamageEXT",
    SwapBuffersWithDamageKhr => "eglSwapBuffersWithDamageKHR",
    SwapInterval => "eglSwapInterval",
    Terminate => "eglTerminate",
    WaitClient => "eglWaitClient",
    WaitGL => "eglWaitGL",
    WaitNative => "eglWaitNative",
    WaitSyncKhr => "eglWaitSyncKHR",
    BindFramebuffer => "glBindFramebuffer",
}
