//! Between the microphone and the call: a frame every 60 ms, whatever the
//! microphone does. The other side takes a gap for a lost connection.

use std::sync::Arc;
use std::time::Duration;

use async_channel::{Receiver, Sender};
use tokio::time::{Instant, sleep_until, timeout_at};

use super::{Counters, FRAME, FRAME_TIME, Line};

/// Runs until the call lets go of its end. Frames pass as they come; the clock
/// only fills in for one that is late, so the two never drift apart.
pub async fn feed(mic: Receiver<Vec<i16>>, call: Sender<Vec<i16>>, line: Arc<Line>, late: Duration) {
    let n = &line.counters;
    let mut due = Instant::now() + FRAME_TIME;
    loop {
        let mut frame = match timeout_at(due, mic.recv()).await {
            Ok(Ok(frame)) if fits(&frame, n) => {
                due = Instant::now() + FRAME_TIME + late;
                frame
            }
            Ok(Ok(_)) => continue,
            missing => {
                // The devices are gone for good: the clock goes on without
                // them. A closed channel answers at once, so this must wait.
                if missing.is_ok() {
                    sleep_until(due).await;
                }
                due = next(due);
                Counters::add(&n.fill);
                vec![0; FRAME]
            }
        };
        // Sound that waited is old sound: only the newest two go on.
        while mic.len() > 1 {
            let Ok(newer) = mic.try_recv() else { break };
            if fits(&newer, n) {
                Counters::add(&n.mic_drop);
                frame = newer;
            }
        }
        if !line.live() {
            frame.fill(0);
        }
        // Pushes the older one out if the call is behind.
        if call.force_send(frame).is_err() {
            return;
        }
    }
}

/// The call drops a frame of another length without a word.
fn fits(frame: &[i16], n: &Counters) -> bool {
    let fits = frame.len() == FRAME;
    Counters::add(if fits { &n.mic } else { &n.bad });
    fits
}

/// The next beat; after a long stop it starts again from now.
fn next(due: Instant) -> Instant {
    (due + FRAME_TIME).max(Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering::Relaxed;

    const LATE: Duration = Duration::from_millis(30);

    struct Bench {
        mic: Sender<Vec<i16>>,
        call: Receiver<Vec<i16>>,
        line: Arc<Line>,
    }

    fn bench(passing: bool) -> Bench {
        let (mic, from_mic) = async_channel::bounded(16);
        let (to_call, call) = async_channel::bounded(64);
        let line = Arc::new(Line::default());
        line.passing.store(passing, Relaxed);
        tokio::spawn(feed(from_mic, to_call, line.clone(), LATE));
        Bench { mic, call, line }
    }

    impl Bench {
        fn received(&self) -> Vec<Vec<i16>> {
            std::iter::from_fn(|| self.call.try_recv().ok()).collect()
        }
    }

    fn first_samples(frames: &[Vec<i16>]) -> Vec<i16> {
        frames.iter().map(|f| f[0]).collect()
    }

    #[tokio::test]
    async fn without_input_silence_goes_out_on_time() {
        let b = bench(true);
        tokio::time::sleep(Duration::from_millis(1030)).await;
        let frames = b.received();
        assert!((16..=18).contains(&frames.len()), "{} frames in a second", frames.len());
        assert!(frames.iter().all(|f| f.len() == FRAME && f.iter().all(|s| *s == 0)));
        assert_eq!(b.line.counters.snapshot().fill, frames.len() as u64);
    }

    #[tokio::test]
    async fn frames_on_time_pass_untouched_and_a_stop_is_filled() {
        let b = bench(true);
        let mut beat = tokio::time::interval(FRAME_TIME);
        for i in 1..=10 {
            beat.tick().await;
            b.mic.send(vec![i; FRAME]).await.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(first_samples(&b.received()), (1..=10).collect::<Vec<_>>());
        assert_eq!(b.line.counters.snapshot().fill, 0);
        // The microphone stops: within 90 ms the first silence is out.
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(b.line.counters.snapshot().fill >= 1);
        b.received();
        b.mic.send(vec![77; FRAME]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(first_samples(&b.received()).contains(&77));
        let n = b.line.counters.snapshot();
        assert_eq!((n.mic, n.bad, n.mic_drop), (11, 0, 0));
    }

    #[tokio::test]
    async fn devices_that_are_gone_do_not_stop_the_clock() {
        let Bench { mic, call, line } = bench(true);
        drop(mic);
        tokio::time::sleep(Duration::from_millis(1030)).await;
        // Anything that spins would have made thousands.
        assert!((16..=18).contains(&line.counters.snapshot().fill));
        assert!((16..=18).contains(&call.len()));
    }

    #[tokio::test]
    async fn a_wrong_length_is_never_passed_on() {
        let b = bench(true);
        for _ in 0..3 {
            b.mic.send(vec![5; 320]).await.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(b.received().iter().all(|f| f.len() == FRAME && f[0] == 0));
        assert_eq!(b.line.counters.snapshot().bad, 3);
    }

    #[tokio::test]
    async fn nobody_hears_the_room_before_the_answer_or_while_muted() {
        let b = bench(false);
        b.mic.send(vec![9; FRAME]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(first_samples(&b.received()), [0]);
        b.line.passing.store(true, Relaxed);
        b.line.muted.store(true, Relaxed);
        b.mic.send(vec![9; FRAME]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(first_samples(&b.received()), [0]);
        b.line.muted.store(false, Relaxed);
        b.mic.send(vec![9; FRAME]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(first_samples(&b.received()), [9]);
        assert_eq!(b.line.counters.snapshot().mic, 3);
    }

    #[tokio::test]
    async fn of_sound_that_waited_only_the_newest_goes_on() {
        let b = bench(true);
        for i in 1..=10 {
            b.mic.try_send(vec![i; FRAME]).unwrap();
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert_eq!(first_samples(&b.received()), [9, 10]);
        let n = b.line.counters.snapshot();
        assert_eq!((n.mic, n.mic_drop), (10, 8));
    }

    #[tokio::test]
    async fn it_ends_with_the_call() {
        let (_mic, from_mic) = async_channel::bounded::<Vec<i16>>(4);
        let (to_call, call) = async_channel::bounded(2);
        drop(call);
        let run = feed(from_mic, to_call, Arc::default(), LATE);
        tokio::time::timeout(Duration::from_secs(1), run).await.expect("the feeder outlived the call");
    }
}
