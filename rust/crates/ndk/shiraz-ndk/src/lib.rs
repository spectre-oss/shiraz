// SPDX-License-Identifier: GPL-3.0-only
//! # Shiraz native services for Rust callers
//!
//! Use the [Android name index](catalog) to find a function, type, field or
//! ownership operation. These APIs use Rust values, slices and callbacks.
//! They export no Android ABI and cannot be called directly from a native APK.
//!
//! The host supplies input, sensor readings, camera frames and audio endpoints.
//! [binder] dispatches transactions locally. [media] reads and writes media
//! containers and provides software image codecs. The default DRM provider
//! reports that protected playback is unavailable. [window] owns CPU images,
//! rendering and presentation. Its software paths do not use a graphics driver.
//!
//! ## Read an event
//!
//! A queue signals its looper when input arrives. The caller takes ownership
//! of the event and reports whether it was handled.
//!
//! ```
//! use shiraz_ndk::input::{InputEvent, InputQueue, KeyEvent};
//! use shiraz_ndk::looper::{INPUT, Looper, Poll};
//! use std::time::Duration;
//!
//! let looper = Looper::prepare();
//! let queue = InputQueue::default();
//! queue.attach(&looper, 7, None).unwrap();
//! queue.push(InputEvent::Key(KeyEvent { key_code: 66, ..KeyEvent::default() })).unwrap();
//! assert_eq!(looper.poll_once(Some(Duration::ZERO)), Poll::Ready { ident: 7, events: INPUT });
//! let event = queue.get_event().unwrap();
//! let handled = matches!(&event, InputEvent::Key(key) if key.key_code == 66);
//! queue.finish(event, handled);
//! assert_eq!(queue.last_handled(), Some(true));
//! ```
//!
//! ## Render and read back a frame
//!
//! A [window::egl::Current] guard binds the context on this thread. After
//! publication, a window snapshot keeps its pixels even when later frames
//! replace the window contents.
//!
//! ```
//! use shiraz_ndk::window::{NativeWindow, egl::{Client, Display, Presentation}, gles::Clear};
//!
//! let window = NativeWindow::new(4, 3).unwrap();
//! let display = Display::software();
//! display.initialize().unwrap();
//! let surface = display.create_window_surface(&window).unwrap();
//! let context = display.create_context(Client::Es2).unwrap();
//! {
//!     let mut current = context.make_current(&surface, &surface).unwrap();
//!     current.gl().state.clear_color = [0.0, 1.0, 0.0, 1.0];
//!     current.gl().clear(Clear::COLOR).unwrap();
//!     assert_eq!(current.swap_buffers().unwrap(), Presentation::Posted);
//! }
//! display.terminate().unwrap();
//! let mut argb = [0; 12];
//! window.snapshot().copy_argb(&mut argb).unwrap();
//! assert_eq!(argb, [0xff00ff00; 12]);
//! ```
//!
//! ## Verification
//!
//! From the project root, run `make rust-ndk-check` for tests, documentation,
//! API coverage checks, formatting and Clippy. To inspect a bounded ELF import
//! list without executing it, run `cargo run -p shiraz-ndk --example imports -- FILE`
//! in the Rust workspace. The [elf] module only reads metadata.
#![forbid(unsafe_code)]
#![deny(rustdoc::broken_intra_doc_links)]

pub use shiraz_binder as binder;
pub use shiraz_elf_loader as elf;
pub use shiraz_icu as icu;
pub use shiraz_media as media;
pub use shiraz_window as window;
pub mod activity;
pub mod assets;
pub mod catalog;
pub mod configuration;
pub mod font;
pub mod input;
pub mod log;
pub mod looper;
pub mod nnapi;
pub mod sensor;
pub mod shared_memory;
pub mod system;
pub mod trace;
