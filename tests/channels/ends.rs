// The same as `ends.kr`, with `sync_channel` of the standard library.
#![allow(dead_code)]
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TryRecvError, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::{sleep, spawn};
use std::time::Duration;

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

struct Loud {
    name: String,
}

impl Drop for Loud {
    fn drop(&mut self) {
        if !self.name.is_empty() {
            println!("closed {}", self.name);
        }
    }
}

fn loud(name: &str) -> Loud {
    Loud { name: name.to_string() }
}

struct Knot {
    name: String,
    own: Option<SyncSender<Knot>>,
}

impl Drop for Knot {
    fn drop(&mut self) {
        println!("closed {}", self.name);
    }
}

fn show(n: Option<i64>) -> String {
    n.map_or("none".to_string(), |n| n.to_string())
}

fn sends_and_crashes(out: SyncSender<i64>) {
    let _ = out.send(1);
    sleep(ms(50));
    let list = vec![1];
    let _ = out.send(list[list.len()]);
}

fn a_sender_crashes() {
    let (sender, receiver) = sync_channel(2);
    spawn(move || sends_and_crashes(sender));
    println!("{} {}", show(receiver.recv().ok()), show(receiver.recv().ok()));
    println!("has ended: {}", receiver.try_recv() == Err(TryRecvError::Disconnected));
}

fn takes_and_crashes(jobs: Receiver<String>) {
    let list = vec![1];
    let Ok(first) = jobs.recv() else { return };
    sleep(ms(20));
    println!("{}", list[first.len()]);
}

fn a_receiver_crashes() {
    let (sender, receiver) = sync_channel(1);
    spawn(move || takes_and_crashes(receiver));
    let mut sent = 0;
    while sender.send(format!("job {sent}")).is_ok() {
        sent += 1;
    }
    println!("sent {}", sent > 0 && sent < 3);
}

fn waits_to_send(out: SyncSender<Loud>, said: SyncSender<String>) {
    let was_sent = out.send(loud("second")).is_ok();
    let _ = said.send(if was_sent { "sent" } else { "not sent" }.to_string());
}

fn waits_and_gets_it_back(out: SyncSender<Loud>, said: SyncSender<String>) {
    let _ = said.send(match out.send(loud("third")) {
        Ok(()) => "sent".to_string(),
        Err(back) => tell("nobody", back.0),
    });
}

fn tell(why: &str, value: Loud) -> String {
    format!("{why} for {}", value.name)
}

fn the_last_receiver_goes() {
    let (sender, receiver) = sync_channel(1);
    let (say, said) = sync_channel(1);
    let _ = sender.send(loud(""));
    // A `Receiver` of the standard library can't be cloned.
    let receiver = Arc::new(receiver);
    let first = spawn({
        let (sender, say) = (sender.clone(), say.clone());
        move || waits_to_send(sender, say)
    });
    sleep(ms(50));
    let other = receiver.clone();
    drop(receiver);
    println!("one receiver is left");
    drop(other);
    println!("{}", said.recv().unwrap());

    let (sender, receiver) = sync_channel(1);
    let _ = sender.send(loud(""));
    let second = spawn(move || waits_and_gets_it_back(sender, say));
    sleep(ms(50));
    drop(receiver);
    println!("{}", said.recv().unwrap());
    println!("{}", first.join().is_ok() && second.join().is_ok());
}

fn a_sender_inside_its_own_channel() {
    let (sender, receiver) = sync_channel(4);
    let _ = sender.send(Knot { name: "a".to_string(), own: Some(sender.clone()) });
    let _ = sender.send(Knot { name: "b".to_string(), own: None });
    drop(sender);
    drop(receiver);
    println!("all gone");
}

fn tries(out: &SyncSender<Loud>, name: &str) -> String {
    match out.try_send(loud(name)) {
        Ok(()) => "sent".to_string(),
        Err(TrySendError::Full(value)) => tell("no room", value),
        Err(TrySendError::Disconnected(value)) => tell("nobody", value),
    }
}

/// `send_timeout` isn't in the stable library.
fn waits(out: &SyncSender<Loud>, name: &str, timeout_ms: u64) -> String {
    match out.try_send(loud(name)) {
        Ok(()) => "sent".to_string(),
        Err(TrySendError::Full(value)) => {
            sleep(ms(timeout_ms));
            tell("too late", value)
        }
        Err(TrySendError::Disconnected(value)) => tell("nobody", value),
    }
}

fn a_value_comes_back() {
    let (sender, receiver) = sync_channel(1);
    println!("{}", tries(&sender, "a"));
    println!("{}", tries(&sender, "b"));
    println!("{}", waits(&sender, "c", 5));
    println!("{}", waits(&sender, "d", 0));
    drop(receiver);
    println!("{}", tries(&sender, "e"));
    println!("{}", waits(&sender, "f", 5));
    println!("{}", waits(&sender, "g", 0));
    let was_sent = sender.send(loud("h")).is_ok();
    println!("{was_sent}");
}

fn many_senders_and_receivers() {
    let (sender, receiver) = sync_channel(8);
    let (done, all_done) = sync_channel::<bool>(1);
    let receiver = Arc::new(Mutex::new(receiver));
    let total = Arc::new(Mutex::new(0));
    for i in 0..3 {
        let (numbers, total, done) = (receiver.clone(), total.clone(), done.clone());
        spawn(move || {
            let mut sum = 0;
            loop {
                let next = numbers.lock().unwrap().recv();
                let Ok(n) = next else { break };
                sum += n;
            }
            *total.lock().unwrap() += sum;
            drop(done);
        });
        let sender = sender.clone();
        spawn(move || {
            for n in i * 1000..i * 1000 + 1000 {
                if sender.send(n).is_err() {
                    println!("nobody");
                }
            }
        });
    }
    drop(receiver);
    drop(sender);
    drop(done);
    println!("{} {}", all_done.recv().is_err(), total.lock().unwrap());
}

fn why_now(reason: TryRecvError) -> String {
    match reason {
        TryRecvError::Empty => "empty".to_string(),
        TryRecvError::Disconnected => "no sender".to_string(),
    }
}

fn now(from: &Receiver<i64>) -> String {
    from.try_recv().map_or_else(why_now, |n| n.to_string())
}

fn soon(from: &Receiver<i64>, limit: Duration) -> String {
    match from.recv_timeout(limit) {
        Ok(n) => n.to_string(),
        Err(RecvTimeoutError::Timeout) => "timed out".to_string(),
        Err(RecvTimeoutError::Disconnected) => "no sender".to_string(),
    }
}

fn nothing_yet_or_nothing_any_more() {
    let (sender, receiver) = sync_channel(2);
    let from = &receiver;
    println!("{} | {} | {} | false", now(from), soon(from, ms(5)), soon(from, ms(0)));
    let _ = sender.send(6);
    let _ = sender.send(7);
    drop(sender);
    println!("{} false", now(from));
    println!("{} true", soon(from, ms(5)));
    let (first, second) = (now(from), soon(from, ms(5)));
    let (third, fourth) = (soon(from, ms(0)), soon(from, Duration::MAX));
    println!("{first} | {second} | {third} | {fourth} | {}", show(from.recv().ok()));
}

fn sends_later(out: SyncSender<i64>, n: i64) {
    sleep(ms(30));
    if n > 0 {
        let _ = out.send(n);
    }
}

fn it_comes_while_somebody_waits() {
    let (sender, receiver) = sync_channel(1);
    let own = sender.clone();
    spawn(move || sends_later(own, 8));
    println!("{} {}", soon(&receiver, ms(60000)), now(&receiver));
    spawn(move || sends_later(sender, 0));
    println!("{} | {}", soon(&receiver, ms(60000)), now(&receiver));
}

fn a_pause_is_no_end() {
    let (sender, receiver) = sync_channel(1);
    spawn(move || {
        for i in 1..11 {
            sleep(ms(20));
            if sender.send(i).is_err() {
                println!("nobody");
            }
        }
    });
    let mut sum = 0;
    let mut pauses = 0;
    loop {
        match receiver.recv_timeout(ms(2)) {
            Ok(n) => sum += n,
            Err(RecvTimeoutError::Timeout) => pauses += 1,
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    println!("{sum} {}", pauses > 0);
}

/// A receiver has only one owner here, so there is one for each channel.
fn nothing_is_lost_before_the_end() {
    let mut sum = 0;
    for round in 0..2000 {
        let (sender, receiver) = sync_channel(2);
        for i in 0..2 {
            let sender = sender.clone();
            spawn(move || {
                for n in 0..round % 4 + i {
                    if sender.send(format!("a text for the heap that nobody may forget {n}")).is_err() {
                        return;
                    }
                }
            });
        }
        drop(sender);
        loop {
            match receiver.recv_timeout(ms(1)) {
                Ok(text) => sum += text.len(),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }
    println!("{sum}");
}

fn what_comes_out_is_a_value() {
    let (sender, receiver) = sync_channel(2);
    let _ = sender.send(loud("thrown away"));
    let _ = sender.send(loud("thrown away too"));
    let _ = receiver.try_recv();
    let _ = receiver.recv_timeout(ms(5));
    if let Err(err) = receiver.try_recv() {
        println!("{}", why_now(err));
    }
    println!("then");
    let (sender, receiver) = sync_channel(2);
    let _ = sender.send(None);
    let _ = sender.send(Some(5));
    drop(sender);
    let ended = loop {
        match receiver.try_recv() {
            Ok(n) => println!("{}", show(n)),
            Err(err) => break err,
        }
    };
    println!("{}", why_now(ended));
}

fn at_the_same_time() {
    let mut all = Vec::new();
    for i in 0..2000 {
        let (sender, receiver) = sync_channel(2);
        all.push(spawn(move || {
            for i in 0..3 {
                if sender.send(format!("a text for the heap that nobody may forget {i}")).is_err() {
                    return;
                }
            }
        }));
        for _ in 0..i % 4 {
            let _ = receiver.recv();
        }
    }
    println!("{}", all.into_iter().all(|task| task.join().is_ok()));
}

fn main() {
    println!("a sender crashes");
    a_sender_crashes();
    println!("a receiver crashes");
    a_receiver_crashes();
    println!("the last receiver goes");
    the_last_receiver_goes();
    println!("a sender inside its own channel");
    a_sender_inside_its_own_channel();
    println!("a value comes back");
    a_value_comes_back();
    println!("many senders and receivers");
    many_senders_and_receivers();
    println!("nothing yet, or nothing any more");
    nothing_yet_or_nothing_any_more();
    println!("it comes while somebody waits");
    it_comes_while_somebody_waits();
    println!("a pause is no end");
    a_pause_is_no_end();
    println!("nothing is lost before the end");
    nothing_is_lost_before_the_end();
    println!("what comes out is a value");
    what_comes_out_is_a_value();
    println!("both ends at the same time");
    at_the_same_time();
}
