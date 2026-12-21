// SPDX-License-Identifier: GPL-3.0-only
//! Thread lifetime and frame pacing cases from tests/native/choreographer.cpp.
use shiraz_ndk::looper::*;
use std::{
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

#[test]
fn phase_alignment_stale_anchor_and_period_limits() {
    let epoch = Instant::now();
    let t = |ns| epoch + Duration::from_nanos(ns);
    let mut phase = VsyncPhase::new(epoch);
    assert_eq!(phase.period().as_nanos(), 16_666_667);
    assert!(phase.set_refresh_rate(120.));
    assert!(!phase.set_refresh_rate(0.));
    assert!(!phase.set_refresh_rate(1000.));
    let period = 8_333_333;
    assert_eq!(phase.period().as_nanos(), u128::from(period));
    phase.note_vsync(t(1_000_000_000), Some(Duration::ZERO));
    assert_eq!(phase.ticks(), 1);
    assert_eq!(
        phase.next_due(t(1_001_000_000), t(1_001_000_000)),
        Some(t(1_008_333_333))
    );
    assert_eq!(
        phase.next_due(t(1_009_000_000), t(1_001_000_000)),
        Some(t(1_016_666_666))
    );
    assert_eq!(
        phase.next_due(epoch, t(1_001_000_000)),
        Some(t(1_008_333_333))
    );
    for ns in [999_999_999, 1_250_000_000, 1_500_000_000] {
        assert_eq!(
            phase.next_due(t(ns), t(ns)),
            Some(t((ns / period + 1) * period))
        );
    }
    assert_eq!(
        phase.next_due(t(1_249_999_999), t(1_249_999_999)),
        Some(t(1_000_000_000 + 31 * period))
    );
    phase.note_vsync(t(2_000_000_000), Some(Duration::from_millis(2)));
    assert_eq!(phase.ticks(), 2);
    assert_eq!(phase.period().as_millis(), 2);
    assert!(phase.set_period(Duration::from_millis(50)));
    assert!(!phase.set_period(Duration::from_millis(51)));
}

#[test]
fn thread_post_late_callbacks_batch_in_posting_order_and_can_repost() {
    thread::spawn(|| {
        assert!(Choreographer::for_thread().is_none());
        let l = Looper::prepare();
        let clock = Choreographer::for_thread().unwrap();
        clock.note_vsync_period(Instant::now(), Duration::from_millis(3));
        let producer_clock = Choreographer::for_thread().unwrap();
        assert_eq!(producer_clock.period().as_millis(), 3);
        let owner = thread::current().id();
        let (tx, rx) = mpsc::channel();
        let start = Instant::now();
        let other = l.clone();
        let repost = clock.clone();
        let producer = tx.clone();
        let delayed = thread::spawn(move || {
            assert_eq!(other.poll_once(Some(Duration::ZERO)), Poll::Unavailable);
            producer_clock
                .post_frame(Duration::from_millis(20), move |when| {
                    assert_eq!(thread::current().id(), owner);
                    producer.send((1, when)).unwrap();
                    repost
                        .post_frame(Duration::ZERO, move |later| {
                            producer.send((3, later)).unwrap()
                        })
                        .unwrap();
                })
                .unwrap()
        })
        .join()
        .unwrap();
        let immediate = clock
            .post_frame(Duration::ZERO, move |when| tx.send((2, when)).unwrap())
            .unwrap();
        // Keep the owner busy until both deadlines have passed.
        thread::sleep(
            delayed
                .max(immediate)
                .saturating_duration_since(Instant::now()),
        );
        let poll = || l.poll_once(Some(Duration::from_secs(2)));
        assert_eq!(poll(), Poll::Callback);
        let (id, when) = rx.try_recv().unwrap();
        assert_eq!(id, 1);
        assert!(when >= delayed && when >= immediate && when - start >= Duration::from_millis(20));
        assert_eq!(rx.try_recv().unwrap(), (2, when));
        assert!(rx.try_recv().is_err());
        assert_eq!(poll(), Poll::Callback);
        let (id, later) = rx.try_recv().unwrap();
        assert_eq!(id, 3);
        assert!(later > when);
        assert_eq!(l.poll_once(Some(Duration::ZERO)), Poll::Timeout);
    })
    .join()
    .unwrap();
}

#[test]
fn owner_exit_releases_cyclic_captures_and_cancels_pending_work() {
    let (looper, frames, source, weak) = thread::spawn(|| {
        let l = Looper::prepare();
        let frames = Choreographer::for_thread().unwrap();
        let payload = Arc::new(0);
        let weak = Arc::downgrade(&payload);
        let cycle = frames.clone();
        let registration = l.register(4, INPUT, None).unwrap();
        frames
            .post_frame(Duration::from_secs(30), move |_| {
                drop((cycle, payload, registration));
                panic!("pending callback ran after exit")
            })
            .unwrap();
        let source = l.register(5, INPUT, None).unwrap();
        (l, frames, source, weak)
    })
    .join()
    .unwrap();
    assert!(weak.upgrade().is_none());
    assert!(!source.signal(INPUT));
    assert!(!looper.post_at(Instant::now(), || unreachable!()));
    assert!(
        frames
            .post_frame(Duration::ZERO, |_| unreachable!())
            .is_none()
    );
    assert!(matches!(
        looper.register(1, INPUT, None),
        Err(RegistrationError::Closed)
    ));
}

#[test]
fn poll_all_zero_timeout_includes_ready_events_after_callbacks() {
    let l = Looper::default();
    let s = Arc::new(l.register(7, INPUT, None).unwrap());
    let trigger = s.clone();
    assert!(l.post_at(Instant::now(), move || assert!(trigger.signal(INPUT))));
    assert_eq!(
        l.poll_all(Some(Duration::ZERO)),
        Poll::Ready {
            ident: 7,
            events: INPUT
        }
    );
}

#[test]
fn preparation_mode_rejects_bad_interest_masks_and_missing_callbacks() {
    thread::spawn(|| {
        Looper::prepare_with_mode(Mode::CallbacksOnly);
        let l = Looper::prepare();
        assert!(matches!(
            l.register(7, INPUT, None),
            Err(RegistrationError::CallbackRequired)
        ));
        for mask in [0, HANGUP, INPUT | ERROR, INPUT | 0x80] {
            assert!(matches!(
                l.register(7, mask, Some(Arc::new(|_| true))),
                Err(RegistrationError::InvalidMask)
            ));
        }
        let s = l
            .register(
                -1,
                INPUT | OUTPUT,
                Some(Arc::new(|events| {
                    assert_eq!(events, OUTPUT | ERROR);
                    false
                })),
            )
            .unwrap();
        assert!(s.signal(OUTPUT | ERROR));
        assert_eq!(l.poll_once(Some(Duration::ZERO)), Poll::Callback);
        assert!(!s.signal(INPUT));
    })
    .join()
    .unwrap();
}
