//! Tries every order in which threads can take their steps, for two parts of the runtime where one missing look leaves a task
//! asleep for good. A test that runs real threads hardly ever hits such an order.
//!
//! These are models, written by hand after the C code: `KrLock` in src/runtime/sync.h, and how the workers search, sleep and wake
//! each other up in src/runtime/tasks.h. **If you change one of the functions named here, change the model too.** Each model can
//! also leave out one step, as a planted mistake, and then the test has to find an order in which something gets stuck.
//!
//! Of the five kinds of queue of a worker there is only one, and it is never full.
//!
//! Not in here: weak memory order (each step sees all earlier ones), and what the clock decides, so there both ways are tried.

use std::collections::HashSet;
use std::hash::Hash;

trait Model: Clone + Eq + Hash + std::fmt::Debug {
    /// Every state that one step of one thread leads to.
    fn next(&self, out: &mut Vec<Self>);
    /// Something that must never be true, such as two owners of a lock.
    fn is_wrong(&self) -> bool;
    /// Everything that should happen has happened.
    fn is_done(&self) -> bool;
}

/// The number of states, or the first one that is wrong or stuck.
fn try_all<M: Model>(start: M) -> Result<usize, String> {
    let mut seen = HashSet::from([start.clone()]);
    let (mut todo, mut next) = (vec![start], Vec::new());
    while let Some(state) = todo.pop() {
        state.next(&mut next);
        if state.is_wrong() || next.is_empty() && !state.is_done() {
            return Err(format!("{} after {} states: {state:?}", if state.is_wrong() { "wrong" } else { "stuck" }, seen.len()));
        }
        todo.extend(next.drain(..).filter(|state| seen.insert(state.clone())));
    }
    Ok(seen.len())
}

// ---- KrLock: kr_mutex_lock_slow and kr_mutex_unlock_slow ----

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum LockStep {
    /// Tries the quick way: only if the lock is free and nobody waits.
    Quick,
    /// Takes the lock of the list. `true`: it was in the list before, and goes to the front.
    Slow(bool),
    Asleep,
    /// Awake, because the lock was free a moment ago.
    TryAgain,
    Inside,
    Done,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum LockMistake {
    None,
    /// Who goes to sleep doesn't leave a note at the lock (KR_LOCK_WAITED).
    NoNote,
    /// Who is given the lock doesn't get the note that others wait too.
    NoteLost,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct Lock {
    holder: Option<usize>,
    /// KR_LOCK_WAITED
    waited: bool,
    list: Vec<usize>,
    at: Vec<LockStep>,
    /// How often each task still wants the lock.
    rounds: Vec<u8>,
    mistake: LockMistake,
}

fn lock(tasks: usize, rounds: u8, mistake: LockMistake) -> Lock {
    Lock { holder: None, waited: false, list: Vec::new(), at: vec![LockStep::Quick; tasks], rounds: vec![rounds; tasks], mistake }
}

impl Model for Lock {
    fn next(&self, out: &mut Vec<Self>) {
        for me in 0..self.at.len() {
            let mut new = self.clone();
            let is_free = self.holder.is_none() && !self.waited;
            match self.at[me] {
                LockStep::Quick if is_free => (new.holder, new.at[me]) = (Some(me), LockStep::Inside),
                LockStep::Quick => new.at[me] = LockStep::Slow(false),
                LockStep::TryAgain => new.at[me] = LockStep::Slow(true),
                LockStep::Slow(_) if is_free => {
                    (new.holder, new.waited, new.at[me]) = (Some(me), !self.list.is_empty(), LockStep::Inside);
                }
                LockStep::Slow(was_there) => {
                    new.waited |= self.mistake != LockMistake::NoNote;
                    new.list.insert(if was_there { 0 } else { self.list.len() }, me);
                    new.at[me] = LockStep::Asleep;
                }
                LockStep::Inside => {
                    new.rounds[me] -= 1;
                    new.at[me] = if new.rounds[me] == 0 { LockStep::Done } else { LockStep::Quick };
                    (new.holder, new.waited) = (None, false);
                    if self.waited && !self.list.is_empty() {
                        let first = new.list.remove(0);
                        // The first one either wakes up and tries again, or it is given the lock. The clock decides that.
                        let mut given = new.clone();
                        new.at[first] = LockStep::TryAgain;
                        (given.holder, given.at[first]) = (Some(first), LockStep::Inside);
                        given.waited = !given.list.is_empty() && self.mistake != LockMistake::NoteLost;
                        out.push(given);
                    }
                }
                LockStep::Asleep | LockStep::Done => continue,
            }
            out.push(new);
        }
    }

    fn is_wrong(&self) -> bool {
        self.at.iter().filter(|at| **at == LockStep::Inside).count() > 1 || self.waited && self.list.is_empty()
    }

    fn is_done(&self) -> bool {
        self.at.iter().all(|at| *at == LockStep::Done)
    }
}

#[test]
fn everybody_gets_the_lock() {
    for (tasks, rounds) in [(2, 3), (3, 2)] {
        let states = try_all(lock(tasks, rounds, LockMistake::None)).unwrap();
        assert!(states > 100, "{tasks} tasks, {rounds} rounds: only {states} states");
    }
    for mistake in [LockMistake::NoNote, LockMistake::NoteLost] {
        let found = try_all(lock(3, 1, mistake));
        assert!(found.is_err(), "{mistake:?} isn't found: {found:?}");
    }
}

// ---- The workers: kr_worker_next, kr_worker_search, kr_worker_steal, kr_worker_stop_searching, kr_worker_sleep, kr_tasks_look and
// kr_tasks_wake_worker. Without the pollers, the watcher, naps, and workers that end. ----

/// What a task does. All of them come from a thread that is no worker, one after the other.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Task {
    /// Ends at once.
    Short(u8),
    /// Keeps its worker until all short ones that came from outside have ended.
    Holds(u8),
    /// Starts one more short one, and keeps its worker until that one has ended.
    Starts(u8),
}

/// The number of the task that `Starts(id)` starts.
fn started_by(id: u8) -> u8 {
    id + 8
}

/// What a thread does after looking whether another worker is needed.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Then {
    Run(Task),
    /// Waits for the task that it has started.
    WaitFor(u8),
    /// Only with `LooksTooEarly`: now the task goes into the queue.
    Push(u8),
    /// The thread outside: the next task.
    More,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum At {
    Next,
    OwnQueue,
    SharedList,
    Announce,
    /// Looks into the queue of this worker.
    Search(usize),
    Stolen(Task, Vec<Task>),
    /// The same, but this worker hasn't said that it searches.
    Helped(Task, Vec<Task>),
    StopSearching(Then),
    /// Counts the tasks that are ready, one queue after the other. `true`: it has seen one.
    Count(usize, bool, Then),
    /// kr_tasks_look: does nobody search, are fewer awake than allowed, and the same again under the lock.
    LookSearching(Then),
    LookAwake(Then),
    LookLock(Then),
    LockedSearching(Then),
    LockedAwake(Then),
    Wake(Then),
    Unlock(Then),
    Go(Then),
    /// kr_worker_sleep, all of it under the lock.
    Sleep,
    SleepAwake,
    SleepSearching,
    SleepNeedSearching,
    SleepNeedAwake,
    SleepCount(usize),
    StayAwake,
    Idle,
    Woken,
    Done,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum WorkerMistake {
    None,
    /// Goes to sleep without looking for tasks once more.
    SleepsWithoutLook,
    /// The last one that stops searching doesn't look whether there is more.
    StopsWithoutLook,
    /// Looks for a worker first, and only then puts the task into the queue.
    LooksTooEarly,
    /// As `StopsWithoutLook`, but only after stealing.
    StealsWithoutLook,
    /// Takes some from another worker without having said that it searches, and doesn't look afterwards.
    HelpsWithoutLook,
    /// Wakes up a worker without looking once more under the lock whether that is needed.
    WakesTooMany,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct Workers {
    queues: Vec<Vec<Task>>,
    shared: Vec<Task>,
    searching: i8,
    awake: i8,
    allowed: i8,
    locked: bool,
    idle: Vec<usize>,
    /// Whether this worker is counted in `searching`.
    searches: Vec<bool>,
    /// The last one is the thread outside.
    at: Vec<At>,
    outside: Vec<Task>,
    /// The tasks that have ended, one bit for each.
    ended: u16,
    /// What `Holds` waits for, and what has to end in all.
    short: u16,
    all: u16,
    mistake: WorkerMistake,
}

/// `S`, `H` and `P` in `tasks` are a `Short`, a `Holds` and a `Starts`.
fn workers(count: usize, tasks: &str, mistake: WorkerMistake) -> Workers {
    let (mut outside, mut short, mut all) = (Vec::new(), 0, 0);
    for (id, kind) in (0u8..).zip(tasks.chars()) {
        all |= 1 << id;
        outside.push(match kind {
            'S' => {
                short |= 1 << id;
                Task::Short(id)
            }
            'H' => Task::Holds(id),
            _ => {
                all |= 1 << started_by(id);
                Task::Starts(id)
            }
        });
    }
    let mut at = vec![At::Idle; count];
    at.push(At::Go(Then::More));
    Workers {
        queues: vec![Vec::new(); count],
        shared: Vec::new(),
        searching: 0,
        awake: 0,
        allowed: count as i8,
        locked: false,
        idle: (0..count).collect(),
        searches: vec![false; count],
        at,
        outside,
        ended: 0,
        short,
        all,
        mistake,
    }
}

/// The same, but all tasks lie in the queue of the first worker. The last worker has just been woken up, and the others are awake.
fn workers_with_a_queue(count: usize, tasks: &str, mistake: WorkerMistake) -> Workers {
    let mut start = workers(count, tasks, mistake);
    start.queues[0] = std::mem::take(&mut start.outside);
    start.at = vec![At::Next; count];
    start.at.push(At::Done);
    start.idle.clear();
    start.awake = count as i8;
    start.searches[count - 1] = true;
    start.searching = 1;
    start
}

impl Workers {
    /// The queue of a worker, or the shared list as number 0.
    fn is_ready(&self, list: usize) -> bool {
        !if list == 0 { &self.shared } else { &self.queues[list - 1] }.is_empty()
    }

    fn after_finding(&self, me: usize, task: Task) -> At {
        if self.searches[me] { At::StopSearching(Then::Run(task)) } else { At::Go(Then::Run(task)) }
    }

    /// Half of the tasks of another worker, one of them apart. They are in no queue now.
    fn take_half(&mut self, from: usize) -> (Task, Vec<Task>) {
        let half = self.queues[from].len().div_ceil(2);
        let mut taken: Vec<Task> = self.queues[from].drain(..half).collect();
        (taken.pop().unwrap(), taken)
    }

    /// `me` goes to sleep, and gives the lock back.
    fn lie_down(&mut self, me: usize) -> At {
        self.idle.push(me);
        self.locked = false;
        At::Idle
    }

    fn stop_searching(&mut self, me: usize) {
        self.searches[me] = false;
        self.searching -= 1;
    }

    fn go_on(&mut self, me: usize, then: Then) -> Option<At> {
        let has_ended = |id: u8| self.ended & 1 << id != 0;
        match then {
            Then::Run(Task::Short(id)) => self.ended |= 1 << id,
            Then::Run(Task::Holds(id)) if self.ended & self.short == self.short => self.ended |= 1 << id,
            Then::Run(Task::Holds(_)) => return None,
            Then::Run(Task::Starts(id)) if self.mistake == WorkerMistake::LooksTooEarly => return Some(At::LookSearching(Then::Push(id))),
            Then::Run(Task::Starts(id)) => {
                self.queues[me].push(Task::Short(started_by(id)));
                return Some(At::LookSearching(Then::WaitFor(id)));
            }
            Then::Push(id) => {
                self.queues[me].push(Task::Short(started_by(id)));
                return Some(At::Go(Then::WaitFor(id)));
            }
            Then::WaitFor(id) if has_ended(started_by(id)) => self.ended |= 1 << id,
            Then::WaitFor(_) => return None,
            Then::More if self.outside.is_empty() => return Some(At::Done),
            Then::More if self.locked => return None,
            Then::More => {
                self.shared.push(self.outside.remove(0));
                return Some(At::LookSearching(Then::More));
            }
        }
        Some(At::Next)
    }

    /// Where `me` is after its next step, or `None` if it has to wait.
    fn step(&mut self, me: usize) -> Option<At> {
        let count = self.queues.len();
        let has_room = self.awake < self.allowed;
        Some(match self.at[me].clone() {
            At::Next if self.awake <= self.allowed => At::OwnQueue,
            At::Next => At::Sleep,
            At::OwnQueue if self.queues[me].is_empty() => At::SharedList,
            At::OwnQueue => {
                let task = self.queues[me].remove(0);
                self.after_finding(me, task)
            }
            At::SharedList if self.shared.is_empty() => At::Announce,
            At::SharedList if self.locked => return None,
            At::SharedList => {
                // It takes several, and the others go into its own queue.
                let part = (self.shared.len() / (self.awake as usize + 1) + 1).min(self.shared.len());
                let mut taken = self.shared.drain(..part);
                let task = taken.next().unwrap();
                self.queues[me].extend(taken);
                self.after_finding(me, task)
            }
            At::Announce => {
                self.searching += i8::from(!self.searches[me]);
                self.searches[me] = true;
                At::Search(0)
            }
            At::Search(from) if from == count => At::Sleep,
            At::Search(from) if from == me || self.queues[from].is_empty() => At::Search(from + 1),
            At::Search(from) => {
                let (task, others) = self.take_half(from);
                At::Stolen(task, others)
            }
            At::Stolen(task, others) => {
                self.queues[me].extend(others);
                if self.mistake == WorkerMistake::StealsWithoutLook {
                    self.stop_searching(me);
                    return Some(At::Go(Then::Run(task)));
                }
                At::StopSearching(Then::Run(task))
            }
            At::Helped(task, others) => {
                // For a moment these were in no queue, and whoever looked just then went to sleep.
                let looks = !others.is_empty() && self.mistake != WorkerMistake::HelpsWithoutLook;
                self.queues[me].extend(others);
                if looks { At::LookSearching(Then::Run(task)) } else { At::Go(Then::Run(task)) }
            }
            At::StopSearching(then) => {
                let is_last = self.searching == 1;
                self.stop_searching(me);
                if is_last && self.mistake != WorkerMistake::StopsWithoutLook { At::Count(0, false, then) } else { At::Go(then) }
            }
            At::Count(list, any, then) if list > count => if any { At::LookSearching(then) } else { At::Go(then) },
            At::Count(list, any, then) => At::Count(list + 1, any || self.is_ready(list), then),
            At::LookSearching(then) => if self.searching == 0 { At::LookAwake(then) } else { At::Go(then) },
            At::LookAwake(then) => if has_room { At::LookLock(then) } else { At::Go(then) },
            At::LookLock(_) | At::Sleep | At::Woken if self.locked => return None,
            At::LookLock(then) => {
                self.locked = true;
                if self.mistake == WorkerMistake::WakesTooMany { At::Wake(then) } else { At::LockedSearching(then) }
            }
            At::LockedSearching(then) => if self.searching == 0 { At::LockedAwake(then) } else { At::Unlock(then) },
            At::LockedAwake(then) => if has_room { At::Wake(then) } else { At::Unlock(then) },
            At::Wake(then) => {
                if let Some(other) = self.idle.pop() {
                    self.searches[other] = true;
                    self.searching += 1;
                    self.awake += 1;
                    self.at[other] = At::Woken;
                }
                At::Unlock(then)
            }
            At::Unlock(then) => {
                self.locked = false;
                At::Go(then)
            }
            At::Go(then) => return self.go_on(me, then),
            At::Sleep => {
                self.locked = true;
                let mine = std::mem::take(&mut self.queues[me]);
                self.shared.splice(..0, mine);
                At::SleepAwake
            }
            At::SleepAwake => {
                self.awake -= 1;
                At::SleepSearching
            }
            At::SleepSearching => {
                if self.searches[me] {
                    self.stop_searching(me);
                }
                if self.mistake == WorkerMistake::SleepsWithoutLook { self.lie_down(me) } else { At::SleepNeedSearching }
            }
            At::SleepNeedSearching => if self.searching == 0 { At::SleepNeedAwake } else { self.lie_down(me) },
            At::SleepNeedAwake => if has_room { At::SleepCount(0) } else { self.lie_down(me) },
            At::SleepCount(list) if list > count => self.lie_down(me),
            At::SleepCount(list) => if self.is_ready(list) { At::StayAwake } else { At::SleepCount(list + 1) },
            At::StayAwake => {
                self.searches[me] = true;
                self.searching += 1;
                self.awake += 1;
                self.locked = false;
                At::Next
            }
            At::Woken => At::Next,
            At::Idle | At::Done => return None,
        })
    }
}

impl Model for Workers {
    fn next(&self, out: &mut Vec<Self>) {
        for me in 0..self.at.len() {
            // Now and then, a worker without a task looks at another one before it looks at the shared list.
            if self.at[me] == At::OwnQueue && self.queues[me].is_empty() && !self.searches[me] {
                for from in (0..self.queues.len()).filter(|from| !self.queues[*from].is_empty()) {
                    let mut new = self.clone();
                    let (task, others) = new.take_half(from);
                    new.at[me] = At::Helped(task, others);
                    out.push(new);
                }
            }
            let mut new = self.clone();
            if let Some(at) = new.step(me) {
                new.at[me] = at;
                out.push(new);
            }
        }
    }

    fn is_wrong(&self) -> bool {
        self.awake < 0 || self.searching < 0 || self.awake > self.allowed
    }

    fn is_done(&self) -> bool {
        self.ended == self.all
    }
}

#[test]
fn no_task_is_left_while_a_worker_sleeps() {
    // With one worker for each `Holds` and one more, nothing may get stuck.
    for (count, tasks) in [(2, "HS"), (2, "PS"), (2, "HSS"), (3, "HSS")] {
        let states = try_all(workers(count, tasks, WorkerMistake::None)).unwrap();
        assert!(states > 1000, "{count} workers, {tasks}: only {states} states");
    }
    let states = try_all(workers_with_a_queue(3, "SHS", WorkerMistake::None)).unwrap();
    assert!(states > 10_000, "only {states} states");
    let found = try_all(workers_with_a_queue(3, "SHS", WorkerMistake::HelpsWithoutLook));
    assert!(found.is_err(), "the tasks that a worker takes from another one can wait behind the first of them: {found:?}");
    // One worker more than may be awake.
    let two_of_three = |mistake| try_all(Workers { allowed: 2, ..workers(3, "HS", mistake) });
    assert!(two_of_three(WorkerMistake::None).unwrap() > 1000);
    let found = two_of_three(WorkerMistake::WakesTooMany);
    assert!(found.is_err(), "more workers can be awake than allowed: {found:?}");
    use WorkerMistake::*;
    for (count, tasks, mistake) in [(2, "PS", SleepsWithoutLook), (2, "HS", StopsWithoutLook), (2, "PS", LooksTooEarly), (3, "HSHSS", StealsWithoutLook)] {
        let found = try_all(workers(count, tasks, mistake));
        assert!(found.is_err(), "{mistake:?} isn't found with {count} workers and {tasks}: {found:?}");
    }
}
