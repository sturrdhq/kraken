//! Tries every order in which threads can take their steps, for three parts of the runtime where one missing look leaves a task
//! asleep for good, or a task is lost. A test that runs real threads hardly ever hits such an order.
//!
//! These are models, written by hand after the C code: `KrLock` in src/runtime/sync.h, and in src/runtime/tasks.h `KrQueue`, and how
//! the workers search, sleep and wake each other up. **If you change one of the functions named here, change the model too.** Each
//! model can also take one step wrong, as a planted mistake, and then the test has to find an order in which something is lost or
//! gets stuck.
//!
//! Of the six kinds of queue of a worker there are only four, for woken tasks, for new ones, for new ones that it has taken in advance,
//! and for new ones that somebody waits for, and none is ever full.
//!
//! Not in here: weak memory order (each step sees all earlier ones), and what the clock decides, so there both ways are tried.

use std::collections::HashMap;
use std::hash::Hash;

trait Model: Clone + Eq + Hash + std::fmt::Debug {
    /// Every state that one step of one thread leads to.
    fn next(&self, out: &mut Vec<Self>);
    /// Something that must never be true, such as two owners of a lock.
    fn is_wrong(&self) -> bool;
    /// Everything that should happen has happened.
    fn is_done(&self) -> bool;
}

/// The number of states, or the first one that is wrong or stuck, or from which nothing leads to the end any more. A state that can
/// still end doesn't have to end soon: the model has no clock.
fn try_all<M: Model>(start: M) -> Result<usize, String> {
    let mut seen = HashMap::from([(start.clone(), 0)]);
    let (mut todo, mut next) = (vec![(start, 0)], Vec::new());
    // Which states lead to this one, and those that are at the end.
    let (mut before, mut ends) = (vec![Vec::new()], Vec::new());
    while let Some((state, number)) = todo.pop() {
        state.next(&mut next);
        if state.is_wrong() || next.is_empty() && !state.is_done() {
            return Err(format!("{} after {} states: {state:?}", if state.is_wrong() { "wrong" } else { "stuck" }, seen.len()));
        }
        if state.is_done() {
            ends.push(number);
        }
        for state in next.drain(..) {
            let new = *seen.entry(state.clone()).or_insert(before.len());
            if new == before.len() {
                before.push(Vec::new());
                todo.push((state, new));
            }
            before[new].push(number);
        }
    }
    let mut can_end = vec![false; before.len()];
    while let Some(number) = ends.pop() {
        if !std::mem::replace(&mut can_end[number], true) {
            ends.extend(&before[number]);
        }
    }
    match seen.iter().filter(|(_, number)| !can_end[**number]).min_by_key(|(_, number)| **number) {
        Some((state, _)) => Err(format!("goes on for ever, {} states: {state:?}", seen.len())),
        None => Ok(seen.len()),
    }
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

// ---- The workers: kr_worker_next, kr_worker_begins_new, kr_shared_pop_some, kr_worker_search, kr_worker_steal,
// kr_worker_stop_searching, kr_worker_next_new, kr_task_awaits, kr_worker_sleep, kr_tasks_look and kr_tasks_wake_worker. Without the
// other kinds, the pollers, naps, and workers that end. Of the watcher there is only that it raises the limit, and wakes up a worker
// if it sees a task. ----

/// What a task does.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Task {
    /// Ends at once.
    Short(u8),
    /// Keeps its worker until all short ones that came from outside have ended.
    Holds(u8),
    /// Starts one more short one, and keeps its worker until that one has ended.
    Starts(u8),
    /// Somebody wakes it up again after each turn, so it never ends.
    Woken,
}

/// The number of the task that `Starts(id)` starts.
fn started_by(id: u8) -> u8 {
    id + 8
}

/// What the thread outside does, which is no worker.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Event {
    New(Task),
    /// Only one worker may be awake.
    Lower,
    /// All workers may be awake again.
    Raise,
}

/// What a thread does after looking whether another worker is needed.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Then {
    Run(Task),
    /// Is about to wait for the task that it has started, see kr_task_awaits.
    WaitFor(u8),
    /// Waits for it.
    Waits(u8),
    /// Only with `LooksTooEarly`: now the task goes into the queue.
    Push(u8),
    /// The next task.
    Turn,
    /// The thread outside: the next event.
    More,
}

/// The queues of each worker, KR_FIRST, KR_NEW, KR_TAKEN and KR_AWAITED: woken tasks, what its own tasks have started, what it has taken
/// in advance, and what its own tasks have started and wait for. FIRST and NEW are also the shared lists.
const FIRST: usize = 0;
const NEW: usize = 1;
const TAKEN: usize = 2;
const AWAITED: usize = 3;
const KINDS: [usize; 4] = [FIRST, NEW, TAKEN, AWAITED];

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum At {
    Next,
    /// The woken ones, here and then in the shared list.
    OwnFirst,
    SharedFirst,
    /// The own queues and the shared list. With `true`, the own new ones come last. Every eighth time it is like that.
    OwnNew,
    OwnTaken(bool),
    SharedLen(bool),
    SharedLock(bool),
    /// So many of the shared ones are for this worker. All but the first are in its queue already.
    SharedTaken(usize),
    OwnNewAtLast,
    Announce,
    /// Looks into the queues of this worker, and has seen some at these.
    Search(usize, [Option<usize>; 4]),
    /// Takes some of what it has seen, from KR_FIRST, then from KR_NEW, KR_TAKEN and KR_AWAITED.
    Steal(usize, [Option<usize>; 4]),
    Stolen(usize, Task, Vec<Task>),
    /// The same, but this worker hasn't said that it searches.
    Helped(Task, Vec<Task>),
    /// It has taken this one out of its new ones, because one of its tasks waits for it. Now it puts back those that came after it, and
    /// then puts it into KR_AWAITED.
    PutBack(Task, Vec<Task>, Then),
    PutAwaited(Task, Then),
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
    /// The limit is higher now. The thread still has the lock, and counts the tasks.
    RaiseCount(usize),
    Go(Then),
    /// kr_worker_sleep, all of it under the lock.
    Sleep,
    SleepTake(usize),
    SleepGive(usize, Vec<Task>),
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
    /// Whoever counts the tasks that are ready leaves out those that were taken in advance.
    CountsWithoutTaken,
    /// Forgets to give back what it has taken in advance when it goes to sleep, and loses it.
    LosesTaken,
    /// While it always has woken tasks, it doesn't look whether another worker has taken new ones in advance.
    ForgetsOthers,
    /// Whoever counts the tasks that are ready leaves out those that somebody waits for.
    CountsWithoutAwaited,
    /// Forgets to give those back when it goes to sleep, and loses them.
    LosesAwaited,
    /// Moves one to those that somebody waits for, and doesn't look afterwards.
    AwaitsWithoutLook,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct Workers {
    queues: [Vec<Vec<Task>>; 4],
    /// The shared list of new ones, and its length as others see it, who don't have the lock.
    shared: Vec<Task>,
    shared_len: usize,
    /// The shared list of woken ones.
    shared_first: Vec<Task>,
    searching: i8,
    awake: i8,
    allowed: i8,
    /// The highest that `allowed` can be.
    most_awake: i8,
    locked: bool,
    idle: Vec<usize>,
    /// Whether this worker is counted in `searching`.
    searches: Vec<bool>,
    /// Whether the last task of this worker was small, so it may take several.
    follows: Vec<bool>,
    /// Whether the last task of this worker was a woken one.
    went_first: Vec<bool>,
    /// The last one is the thread outside.
    at: Vec<At>,
    outside: Vec<Event>,
    /// The tasks that have ended, one bit for each.
    ended: u16,
    /// What `Holds` waits for, and what has to end in all.
    short: u16,
    all: u16,
    mistake: WorkerMistake,
}

/// `S`, `H`, `P` and `W` in `events` are a `Short`, a `Holds`, a `Starts` and a `Woken`, and `-` and `+` are `Lower` and `Raise`.
fn workers(count: usize, events: &str, mistake: WorkerMistake) -> Workers {
    let (mut outside, mut short, mut all) = (Vec::new(), 0, 0);
    for (id, kind) in (0u8..).zip(events.chars()) {
        let task = match kind {
            '-' | '+' => {
                outside.push(if kind == '-' { Event::Lower } else { Event::Raise });
                continue;
            }
            'W' => {
                outside.push(Event::New(Task::Woken));
                continue;
            }
            'S' => {
                short |= 1 << id;
                Task::Short(id)
            }
            'H' => Task::Holds(id),
            _ => {
                all |= 1 << started_by(id);
                Task::Starts(id)
            }
        };
        all |= 1 << id;
        outside.push(Event::New(task));
    }
    let mut at = vec![At::Idle; count];
    at.push(At::Go(Then::More));
    Workers {
        queues: KINDS.map(|_| vec![Vec::new(); count]),
        shared: Vec::new(),
        shared_len: 0,
        shared_first: Vec::new(),
        searching: 0,
        awake: 0,
        allowed: count as i8,
        most_awake: count as i8,
        locked: false,
        idle: (0..count).collect(),
        searches: vec![false; count],
        follows: vec![false; count],
        went_first: vec![false; count],
        at,
        outside,
        ended: 0,
        short,
        all,
        mistake,
    }
}

/// The same, but the first tasks are ready already: `taken` in the queue of the first worker, which has taken them in advance, and then
/// `shared` in the shared list. The workers have just ended a small task. With `one_sleeps`, the last one sleeps, and the one before it
/// searches. Without that one, somebody would have looked for the last one.
fn busy_workers(count: usize, one_sleeps: bool, taken: usize, shared: usize, events: &str, mistake: WorkerMistake) -> Workers {
    let mut start = workers(count, events, mistake);
    let mut ready = start.outside.drain(..taken + shared).map(|event| match event {
        Event::New(task) => task,
        _ => panic!("the first ones have to be tasks"),
    });
    start.queues[TAKEN][0] = ready.by_ref().take(taken).collect();
    start.shared = ready.collect();
    start.shared_len = shared;
    start.idle.clear();
    start.awake = count as i8;
    start.follows.fill(true);
    start.at[..count].fill(At::Next);
    if one_sleeps {
        start.at[count - 1] = At::Idle;
        start.idle.push(count - 1);
        start.awake -= 1;
        start.searches[count - 2] = true;
        start.searching = 1;
    }
    start
}

impl Workers {
    /// As in kr_tasks_ready: for each kind the shared list, and then the queues of the workers.
    fn is_ready(&self, list: usize) -> bool {
        let (kind, place) = (list / self.at.len(), list % self.at.len());
        if place > 0 { !self.queues[kind][place - 1].is_empty() } else { [self.shared_first.len(), self.shared_len, 0, 0][kind] > 0 }
    }

    fn lists(&self) -> usize {
        self.at.len()
            * match self.mistake {
                WorkerMistake::CountsWithoutTaken => 2,
                WorkerMistake::CountsWithoutAwaited => 3,
                _ => KINDS.len(),
            }
    }

    fn after_finding(&mut self, me: usize, task: Task) -> At {
        self.went_first[me] = task == Task::Woken;
        if self.searches[me] { At::StopSearching(Then::Run(task)) } else { At::Go(Then::Run(task)) }
    }

    fn after_shared(own_last: bool) -> At {
        if own_last { At::OwnNewAtLast } else { At::Announce }
    }

    /// kr_worker_has_new
    fn has_new(&self, me: usize) -> bool {
        self.shared_len > 0 || [NEW, TAKEN, AWAITED].iter().any(|kind| !self.queues[*kind][me].is_empty())
    }

    /// Half of the tasks of another worker, one of them apart. They are in no queue now.
    fn take_half(&mut self, kind: usize, from: usize) -> Option<(Task, Vec<Task>)> {
        let queue = &mut self.queues[kind][from];
        let mut taken: Vec<Task> = queue.drain(..queue.len().div_ceil(2)).collect();
        taken.pop().map(|task| (task, taken))
    }

    /// kr_shared_pop_some, up to the moment when the others are in the queue. The caller has the lock.
    fn take_shared(&mut self, me: usize, own_last: bool, several: bool) -> At {
        if self.shared.is_empty() {
            self.locked = false;
            return Self::after_shared(own_last);
        }
        let len = self.shared.len();
        let part = if several { (len / (self.awake as usize + 1) + 1).min(len) } else { 1 };
        let others = self.shared[1..part].to_vec();
        self.queues[TAKEN][me].extend(others);
        At::SharedTaken(part)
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
            Then::Run(Task::Short(id)) => {
                self.follows[me] = true;
                self.ended |= 1 << id;
            }
            Then::Run(Task::Holds(id)) if self.ended & self.short == self.short => {
                self.follows[me] = false;
                self.ended |= 1 << id;
            }
            Then::Run(Task::Holds(_)) => return None,
            Then::Run(Task::Woken) => {
                self.queues[FIRST][me].push(Task::Woken);
                return Some(At::LookSearching(Then::Turn));
            }
            Then::Turn => {}
            Then::Run(Task::Starts(id)) if self.mistake == WorkerMistake::LooksTooEarly => return Some(At::LookSearching(Then::Push(id))),
            Then::Run(Task::Starts(id)) => {
                self.queues[NEW][me].push(Task::Short(started_by(id)));
                return Some(At::LookSearching(Then::WaitFor(id)));
            }
            Then::Push(id) => {
                self.queues[NEW][me].push(Task::Short(started_by(id)));
                return Some(At::Go(Then::WaitFor(id)));
            }
            Then::WaitFor(id) => return Some(At::Go(Then::Waits(id))),
            Then::Waits(id) if has_ended(started_by(id)) => {
                self.follows[me] = false;
                self.ended |= 1 << id;
            }
            Then::Waits(_) => return None,
            Then::More if self.outside.is_empty() => return Some(At::Done),
            Then::More if self.locked => return None,
            Then::More => match self.outside.remove(0) {
                Event::New(Task::Woken) => {
                    self.shared_first.push(Task::Woken);
                    return Some(At::LookSearching(Then::More));
                }
                Event::New(task) => {
                    self.shared.push(task);
                    self.shared_len += 1;
                    return Some(At::LookSearching(Then::More));
                }
                Event::Lower => {
                    self.allowed = 1;
                    return Some(At::Go(Then::More));
                }
                Event::Raise => {
                    self.allowed = self.most_awake;
                    self.locked = true;
                    return Some(At::RaiseCount(0));
                }
            },
        }
        Some(At::Next)
    }

    /// Where `me` is after its next step, or `None` if it has to wait.
    fn step(&mut self, me: usize) -> Option<At> {
        let count = self.searches.len();
        let has_room = self.awake < self.allowed;
        Some(match self.at[me].clone() {
            At::Next if self.awake <= self.allowed => At::OwnFirst,
            At::Next => At::Sleep,
            At::OwnFirst if self.queues[FIRST][me].is_empty() => At::SharedFirst,
            At::OwnFirst => {
                let task = self.queues[FIRST][me].remove(0);
                self.after_finding(me, task)
            }
            At::SharedFirst if self.shared_first.is_empty() => At::OwnNew,
            At::SharedFirst if self.locked => return None,
            At::SharedFirst => {
                let task = self.shared_first.remove(0);
                self.after_finding(me, task)
            }
            // It wanted a new one before its woken ones, but somebody else was quicker.
            At::Announce if !self.queues[FIRST][me].is_empty() => At::OwnFirst,
            At::OwnNew | At::OwnNewAtLast if !self.queues[NEW][me].is_empty() => {
                let task = self.queues[NEW][me].remove(0);
                self.after_finding(me, task)
            }
            At::OwnNew | At::OwnNewAtLast if !self.queues[AWAITED][me].is_empty() => {
                let task = self.queues[AWAITED][me].remove(0);
                self.after_finding(me, task)
            }
            At::OwnNew => At::OwnTaken(false),
            At::OwnNewAtLast => At::Announce,
            At::OwnTaken(own_last) if self.queues[TAKEN][me].is_empty() => At::SharedLen(own_last),
            At::OwnTaken(_) => {
                let task = self.queues[TAKEN][me].remove(0);
                self.after_finding(me, task)
            }
            At::SharedLen(own_last) => if self.shared_len > 0 { At::SharedLock(own_last) } else { Self::after_shared(own_last) },
            At::SharedLock(_) if self.locked => return None,
            At::SharedLock(own_last) => {
                self.locked = true;
                self.take_shared(me, own_last, self.follows[me])
            }
            At::SharedTaken(part) => {
                let task = self.shared[0];
                self.shared.drain(..part);
                self.shared_len -= part;
                self.locked = false;
                self.after_finding(me, task)
            }
            At::Announce => {
                self.follows[me] = false;
                self.searching += i8::from(!self.searches[me]);
                self.searches[me] = true;
                At::Search(0, [None; 4])
            }
            At::Search(from, seen) if from == count => At::Steal(FIRST, seen),
            At::Search(from, mut seen) => {
                for kind in KINDS {
                    if from != me && !self.queues[kind][from].is_empty() {
                        seen[kind] = seen[kind].or(Some(from));
                    }
                }
                At::Search(from + 1, seen)
            }
            At::Steal(kind, seen) => match seen[kind].and_then(|from| self.take_half(kind, from)) {
                Some((task, others)) => At::Stolen(kind, task, others),
                None if kind < AWAITED => At::Steal(kind + 1, seen),
                None => At::Sleep,
            },
            At::Stolen(kind, task, others) => {
                self.queues[kind][me].extend(others);
                if self.mistake == WorkerMistake::StealsWithoutLook {
                    self.stop_searching(me);
                    return Some(At::Go(Then::Run(task)));
                }
                At::StopSearching(Then::Run(task))
            }
            At::Helped(task, others) => {
                // For a moment these were in no queue, and whoever looked just then went to sleep.
                let looks = !others.is_empty() && self.mistake != WorkerMistake::HelpsWithoutLook;
                self.queues[TAKEN][me].extend(others);
                match self.after_finding(me, task) {
                    At::Go(then) if looks => At::LookSearching(then),
                    at => at,
                }
            }
            At::PutBack(task, others, then) => {
                self.queues[NEW][me].extend(others);
                At::PutAwaited(task, then)
            }
            At::PutAwaited(task, then) => {
                self.queues[AWAITED][me].push(task);
                if self.mistake == WorkerMistake::AwaitsWithoutLook { At::Go(then) } else { At::LookSearching(then) }
            }
            At::StopSearching(then) => {
                let is_last = self.searching == 1;
                self.stop_searching(me);
                if is_last && self.mistake != WorkerMistake::StopsWithoutLook { At::Count(0, false, then) } else { At::Go(then) }
            }
            At::Count(list, any, then) if list == self.lists() => if any { At::LookSearching(then) } else { At::Go(then) },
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
            At::RaiseCount(list) if list == self.lists() => At::Unlock(Then::More),
            At::RaiseCount(list) => if self.is_ready(list) { At::LockedAwake(Then::More) } else { At::RaiseCount(list + 1) },
            At::Go(then) => return self.go_on(me, then),
            At::Sleep => {
                self.locked = true;
                At::SleepTake(FIRST)
            }
            At::SleepTake(kind) if kind > AWAITED => At::SleepAwake,
            At::SleepTake(kind) if self.queues[kind][me].is_empty() => At::SleepTake(kind + 1),
            At::SleepTake(kind) => At::SleepGive(kind, std::mem::take(&mut self.queues[kind][me])),
            At::SleepGive(FIRST, tasks) => {
                self.shared_first.extend(tasks);
                At::SleepTake(NEW)
            }
            At::SleepGive(TAKEN, _) if self.mistake == WorkerMistake::LosesTaken => At::SleepAwake,
            At::SleepGive(AWAITED, _) if self.mistake == WorkerMistake::LosesAwaited => At::SleepAwake,
            At::SleepGive(kind, tasks) => {
                // Those that were taken in advance go to the front, and all others to the end.
                self.shared_len += tasks.len();
                let place = if kind == TAKEN { 0 } else { self.shared.len() };
                self.shared.splice(place..place, tasks);
                At::SleepTake(kind + 1)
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
            At::SleepCount(list) if list == self.lists() => self.lie_down(me),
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

    /// What `me` can also do instead of its next step, because it depends on a clock or on how often it was there.
    fn other_steps(&self, me: usize, out: &mut Vec<Self>) {
        let mut add = |change: &dyn Fn(&mut Self) -> At| {
            let mut new = self.clone();
            new.at[me] = change(&mut new);
            out.push(new);
        };
        match self.at[me] {
            // It has had a woken one, and it is time for a new one. If it has none, it looks at one other worker.
            At::OwnFirst if self.went_first[me] && self.has_new(me) => add(&|_| At::OwnNew),
            At::OwnFirst if self.went_first[me] && self.mistake != WorkerMistake::ForgetsOthers => {
                for from in (0..self.searches.len()).filter(|from| !self.queues[TAKEN][*from].is_empty()) {
                    add(&|new| {
                        let (task, others) = new.take_half(TAKEN, from).unwrap();
                        At::Helped(task, others)
                    });
                }
            }
            At::OwnNew | At::OwnNewAtLast if !self.queues[NEW][me].is_empty() || !self.queues[AWAITED][me].is_empty() => {
                if self.at[me] == At::OwnNew {
                    add(&|_| At::OwnTaken(true));
                }
                // Those that somebody waits for go first most of the time, but not always.
                if !self.queues[NEW][me].is_empty() && !self.queues[AWAITED][me].is_empty() {
                    add(&|new| {
                        let task = new.queues[AWAITED][me].remove(0);
                        new.after_finding(me, task)
                    });
                }
            }
            // Now and then it looks at another worker before it looks at the shared list.
            At::OwnTaken(_) if self.queues[TAKEN][me].is_empty() => {
                for from in (0..self.searches.len()).filter(|from| !self.queues[TAKEN][*from].is_empty()) {
                    add(&|new| {
                        let (task, others) = new.take_half(TAKEN, from).unwrap();
                        At::Helped(task, others)
                    });
                }
            }
            // Its task waits for one that has not begun yet. Here that can be any new one, and it can do so several times.
            At::Go(Then::WaitFor(id)) => {
                for place in 0..self.queues[NEW][me].len() {
                    add(&|new| {
                        let others = new.queues[NEW][me].split_off(place + 1);
                        At::PutBack(new.queues[NEW][me].pop().unwrap(), others, Then::WaitFor(id))
                    });
                }
            }
            // The system stopped the small task for a while, so it didn't look small.
            At::SharedLock(own_last) if !self.locked && self.follows[me] && self.shared.len() > 1 => add(&|new| {
                new.locked = true;
                new.take_shared(me, own_last, false)
            }),
            _ => {}
        }
    }
}

impl Model for Workers {
    fn next(&self, out: &mut Vec<Self>) {
        for me in 0..self.at.len() {
            self.other_steps(me, out);
            let mut new = self.clone();
            if let Some(at) = new.step(me) {
                new.at[me] = at;
                out.push(new);
            }
        }
    }

    fn is_wrong(&self) -> bool {
        self.awake < 0 || self.searching < 0 || self.awake > self.most_awake
    }

    fn is_done(&self) -> bool {
        self.ended == self.all
    }
}

#[test]
fn no_task_is_left_while_a_worker_sleeps() {
    // With one worker for each `Holds` and `Starts` and one more, nothing may get stuck.
    for (count, events) in [(2, "HS"), (2, "PS"), (2, "SS-+")] {
        let states = try_all(workers(count, events, WorkerMistake::None)).unwrap();
        assert!(states > 1000, "{count} workers, {events}: only {states} states");
    }
    for (count, one_sleeps, taken, shared, events) in [(2, false, 3, 0, "SHS"), (2, false, 1, 0, "S-+")] {
        let states = try_all(busy_workers(count, one_sleeps, taken, shared, events, WorkerMistake::None)).unwrap();
        assert!(states > 1000, "{count} workers, {taken} taken, {shared} shared, {events}: only {states} states");
    }
    // One worker more than may be awake.
    let two_of_three = |mistake| try_all(Workers { allowed: 2, most_awake: 2, ..workers(3, "HS", mistake) });
    assert!(two_of_three(WorkerMistake::None).unwrap() > 1000);
    let found = two_of_three(WorkerMistake::WakesTooMany);
    assert!(found.is_err(), "more workers can be awake than allowed: {found:?}");
    use WorkerMistake::*;
    for (count, events, mistake) in [(2, "SH", SleepsWithoutLook), (2, "HS", StopsWithoutLook), (2, "SP", LooksTooEarly)] {
        let found = try_all(workers(count, events, mistake));
        assert!(found.is_err(), "{mistake:?} isn't found with {count} workers and {events}: {found:?}");
    }
    // The first worker has started `new` of these itself, and one of its tasks can wait for any of them.
    let own_new = |new: usize, events: &str, mistake| {
        let mut start = busy_workers(2, false, new, 0, events, mistake);
        start.queues.swap(NEW, TAKEN);
        try_all(start)
    };
    for (new, events, mistake) in [(2, "PS", AwaitsWithoutLook), (2, "PS", CountsWithoutAwaited), (2, "PS-+", LosesAwaited)] {
        assert!(own_new(new, events, None).unwrap() > 1000);
        let found = own_new(new, events, mistake);
        assert!(found.is_err(), "{mistake:?} isn't found with {events}: {found:?}");
    }
    let small = [("HS", 1, StealsWithoutLook), ("SHS", 3, HelpsWithoutLook), ("SHS", 3, CountsWithoutTaken), ("S-+", 1, LosesTaken)];
    // All workers but the first one always have a woken task, so nobody searches.
    let beside_woken = |count: usize, events: &str, mistake| {
        let mut start = busy_workers(count, false, events.len(), 0, events, mistake);
        start.queues[FIRST][1..].fill(vec![Task::Woken]);
        start.went_first[1..].fill(true);
        try_all(start)
    };
    assert!(beside_woken(2, "HSS", None).unwrap() > 100);
    let found = beside_woken(2, "HSS", ForgetsOthers);
    assert!(found.is_err(), "a new task can wait for ever behind a long one: {found:?}");
    for (events, taken, mistake) in small {
        let found = try_all(busy_workers(2, false, taken, 0, events, mistake));
        assert!(found.is_err(), "{mistake:?} isn't found with {taken} taken of {events}: {found:?}");
    }
}

// ---- KrQueue: kr_queue_put, kr_queue_pop, kr_queue_take and kr_queue_steal ----

/// KR_QUEUE_SIZE, KR_QUEUE_LAST and KR_QUEUE_PLACE. The first two are smaller here.
const SIZE: u64 = 4;
const LAST: usize = 3;
const PLACE: u64 = 1 << 16;

/// What the owner of the first queue does.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum QueueOp {
    Put,
    Pop,
    /// Takes the newest one, or the one that so many were put in after.
    Take(u8),
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum QueueStep {
    Next,
    /// The tasks that are left to put in, and what the thread has seen in `ends`.
    Put(Vec<u8>),
    PutStore(Vec<u8>, u64),
    PutAdd(Vec<u8>),
    Pop,
    PopRead(u64),
    PopTry(u64, u8),
    Take(u8),
    /// So many of the last ones aren't it.
    TakeLook(u8, u64, usize),
    /// Reads those that come after it.
    TakeCopy(u8, u64, usize, Vec<u8>),
    TakeTry(u8, u64, Vec<u8>),
    /// From this queue.
    Steal(usize),
    /// Has read this one last, and so many are in the own queue already, where nobody sees them yet.
    StealRead(usize, u64, u64, u8),
    /// The number of the place when it looked first, and how many it wants.
    StealTry(usize, u64, u64, u64, u8),
    StealAdd(u64),
    Done,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum QueueMistake {
    None,
    /// `kr_queue_take` leaves the place as it is.
    TakeKeepsPlace,
    /// The place goes on by one, as if the first one were taken.
    TakeMovesPlace,
    /// Those after the one that was taken come back in the wrong order.
    PutsBackTurned,
    /// The length goes up before the task is there.
    AddsFirst,
    /// A thief tries again although others have been taken.
    StealsWithOldView,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct Queues {
    /// The queue of the owner, and then the one of each thief. 0 is no task.
    slots: Vec<[u8; SIZE as usize]>,
    ends: Vec<u64>,
    /// What the owner still does, the next one last, and how often each thief still looks.
    ops: Vec<QueueOp>,
    looks: Vec<u8>,
    at: Vec<QueueStep>,
    /// So many tasks were made. They have the numbers from 1 on.
    made: u8,
    /// Those that somebody has taken for good, one bit for each.
    begun: u16,
    /// Something was taken twice or from the wrong end.
    wrong: bool,
    mistake: QueueMistake,
}

/// `ready` tasks are in the queue of the owner, and the first of them is at `place`.
fn queues(place: u64, ready: u8, ops: &[QueueOp], looks: &[u8], mistake: QueueMistake) -> Queues {
    let count = looks.len() + 1;
    let mut slots = vec![[0; SIZE as usize]; count];
    for n in 0..ready {
        slots[0][((place + u64::from(n)) % SIZE) as usize] = n + 1;
    }
    Queues {
        slots,
        ends: (0..count).map(|me| if me == 0 { place.wrapping_mul(PLACE) + u64::from(ready) } else { 0 }).collect(),
        ops: ops.iter().rev().copied().collect(),
        looks: looks.to_vec(),
        at: vec![QueueStep::Next; count],
        made: ready,
        begun: 0,
        wrong: false,
        mistake,
    }
}

impl Queues {
    /// kr_queue_at
    fn slot(&mut self, queue: usize, ends: u64, n: u64) -> &mut u8 {
        &mut self.slots[queue][((ends / PLACE + n) % SIZE) as usize]
    }

    /// What everybody can see in this queue.
    fn tasks(&self, queue: usize) -> impl Iterator<Item = u8> {
        let ends = self.ends[queue];
        (0..ends % PLACE).map(move |n| self.slots[queue][((ends / PLACE + n) % SIZE) as usize])
    }

    fn begin(&mut self, task: u8) {
        self.wrong |= task == 0 || self.begun & 1 << task != 0;
        self.begun |= 1 << task;
    }

    /// The compare-exchange. It returns what is there if that isn't `seen`.
    fn change(&mut self, queue: usize, seen: u64, to: u64) -> Result<(), u64> {
        if self.ends[queue] != seen {
            return Err(self.ends[queue]);
        }
        self.ends[queue] = to;
        Ok(())
    }

    fn step(&mut self, me: usize, from: usize) -> QueueStep {
        match self.at[me].clone() {
            QueueStep::Next if me > 0 && !self.ends[me].is_multiple_of(PLACE) => QueueStep::Pop,
            QueueStep::Next if me > 0 => {
                self.looks[me - 1] -= 1;
                QueueStep::Steal(from)
            }
            QueueStep::Next => match self.ops.pop() {
                None => QueueStep::Done,
                Some(QueueOp::Put) => {
                    self.made += 1;
                    QueueStep::Put(vec![self.made])
                }
                Some(QueueOp::Pop) => QueueStep::Pop,
                Some(QueueOp::Take(after)) => QueueStep::Take(self.made.saturating_sub(after)),
            },
            QueueStep::Put(tasks) if tasks.is_empty() => QueueStep::Next,
            QueueStep::Put(tasks) if self.ends[me] % PLACE == SIZE => {
                // It goes into the shared list. But there has to be room for those that come back.
                self.wrong |= tasks[0] != self.made;
                self.begin(tasks[0]);
                QueueStep::Next
            }
            QueueStep::Put(tasks) => {
                let seen = self.ends[me];
                if self.mistake == QueueMistake::AddsFirst {
                    self.ends[me] = seen.wrapping_add(1);
                }
                QueueStep::PutStore(tasks, seen)
            }
            QueueStep::PutStore(tasks, seen) => {
                *self.slot(me, seen, seen % PLACE) = tasks[0];
                if self.mistake == QueueMistake::AddsFirst { QueueStep::Put(tasks[1..].to_vec()) } else { QueueStep::PutAdd(tasks) }
            }
            QueueStep::PutAdd(tasks) => {
                self.ends[me] = self.ends[me].wrapping_add(1);
                QueueStep::Put(tasks[1..].to_vec())
            }
            QueueStep::Pop => QueueStep::PopRead(self.ends[me]),
            QueueStep::PopRead(seen) if seen.is_multiple_of(PLACE) => QueueStep::Next,
            QueueStep::PopRead(seen) => QueueStep::PopTry(seen, *self.slot(me, seen, 0)),
            QueueStep::PopTry(seen, task) => {
                let right = self.tasks(me).next();
                match self.change(me, seen, seen.wrapping_add(PLACE).wrapping_sub(1)) {
                    Err(seen) => QueueStep::PopRead(seen),
                    Ok(()) => {
                        self.wrong |= right != Some(task);
                        self.begin(task);
                        QueueStep::Next
                    }
                }
            }
            QueueStep::Take(task) => QueueStep::TakeLook(task, self.ends[me], 0),
            QueueStep::TakeLook(_, seen, after) if after == LAST || after as u64 == seen % PLACE => QueueStep::Next,
            QueueStep::TakeLook(task, seen, after) => {
                if *self.slot(me, seen, seen % PLACE - 1 - after as u64) == task {
                    QueueStep::TakeCopy(task, seen, after, Vec::new())
                } else {
                    QueueStep::TakeLook(task, seen, after + 1)
                }
            }
            QueueStep::TakeCopy(task, seen, after, others) if others.len() == after => QueueStep::TakeTry(task, seen, others),
            QueueStep::TakeCopy(task, seen, after, mut others) => {
                others.push(*self.slot(me, seen, seen % PLACE - (after - others.len()) as u64));
                QueueStep::TakeCopy(task, seen, after, others)
            }
            QueueStep::TakeTry(task, seen, mut others) => {
                let moves = match self.mistake {
                    QueueMistake::TakeKeepsPlace => 0,
                    QueueMistake::TakeMovesPlace => PLACE,
                    _ => SIZE * PLACE,
                };
                match self.change(me, seen, seen.wrapping_add(moves).wrapping_sub(others.len() as u64 + 1)) {
                    Err(seen) => QueueStep::TakeLook(task, seen, 0),
                    Ok(()) => {
                        self.begin(task);
                        if self.mistake == QueueMistake::PutsBackTurned {
                            others.reverse();
                        }
                        QueueStep::Put(others)
                    }
                }
            }
            QueueStep::Steal(from) => QueueStep::StealRead(from, self.ends[from], 0, 0),
            QueueStep::StealRead(from, seen, read, task) => {
                let half = (seen % PLACE).div_ceil(2);
                if half == 0 {
                    QueueStep::Next
                } else if read == half {
                    QueueStep::StealTry(from, seen, seen / PLACE, half, task)
                } else {
                    let task = *self.slot(from, seen, read);
                    let own = self.ends[me];
                    *self.slot(me, own, read) = task;
                    QueueStep::StealRead(from, seen, read + 1, task)
                }
            }
            QueueStep::StealTry(from, seen, place, half, task) => {
                match self.change(from, seen, seen.wrapping_add(half * PLACE).wrapping_sub(half)) {
                    Ok(()) => {
                        self.begin(task);
                        if half > 1 { QueueStep::StealAdd(half - 1) } else { QueueStep::Next }
                    }
                    // More can have come.
                    Err(now) if now / PLACE == place => QueueStep::StealTry(from, now, place, half, task),
                    Err(now) if self.mistake == QueueMistake::StealsWithOldView && now % PLACE >= half => {
                        QueueStep::StealTry(from, now, place, half, task)
                    }
                    Err(now) => QueueStep::StealRead(from, now, 0, 0),
                }
            }
            QueueStep::StealAdd(others) => {
                self.ends[me] = self.ends[me].wrapping_add(others);
                QueueStep::Next
            }
            QueueStep::Done => unreachable!(),
        }
    }
}

impl Model for Queues {
    fn next(&self, out: &mut Vec<Self>) {
        for me in 0..self.at.len() {
            let begins = me > 0 && self.at[me] == QueueStep::Next && self.ends[me].is_multiple_of(PLACE);
            // A thief looks at any of the others.
            for from in 0..if begins { self.at.len() } else { 1 } {
                if self.at[me] == QueueStep::Done || begins && from == me {
                    continue;
                }
                let mut new = self.clone();
                new.at[me] = if begins && new.looks[me - 1] == 0 { QueueStep::Done } else { new.step(me, from) };
                out.push(new);
            }
        }
    }

    /// Each task was taken once at most. Those in a queue are in the order in which they were put in, and nobody has them.
    fn is_wrong(&self) -> bool {
        let mut seen = self.begun;
        self.wrong || (0..self.ends.len()).any(|queue| {
            let mut before = 0;
            self.tasks(queue).any(|task| {
                let wrong = task <= before || seen & 1 << task != 0;
                seen |= 1 << task;
                before = task;
                wrong
            })
        })
    }

    /// Nothing is lost.
    fn is_done(&self) -> bool {
        let left = (0..self.ends.len()).flat_map(|queue| self.tasks(queue)).fold(self.begun, |all, task| all | 1 << task);
        self.at.iter().all(|at| *at == QueueStep::Done) && left == (2 << self.made) - 2
    }
}

#[test]
fn a_queue_loses_no_task_and_gives_none_twice() {
    use QueueOp::*;
    const OPS: [QueueOp; 5] = [Put, Pop, Take(0), Take(1), Take(2)];
    // Whatever the owner does twice in a row, beside a thief that looks twice. The place starts at 0, and just before it is 0 again.
    let first_mistake = |mistake| {
        for (ready, place, first, second) in (0..=4).flat_map(|ready| {
            [0, (1 << 48) - 3].into_iter().flat_map(move |place| OPS.into_iter().flat_map(move |a| OPS.map(|b| (ready, place, a, b))))
        }) {
            try_all(queues(place, ready, &[first, second], &[2], mistake))?;
        }
        Ok::<(), String>(())
    };
    first_mistake(QueueMistake::None).unwrap();
    // Two thieves, who also take from each other.
    for op in [Take(0), Take(1)] {
        let states = try_all(queues(0, 4, &[op], &[1, 1], QueueMistake::None)).unwrap();
        assert!(states > 1000, "{op:?}: only {states} states");
    }
    use QueueMistake::*;
    for mistake in [TakeKeepsPlace, TakeMovesPlace, PutsBackTurned, AddsFirst, StealsWithOldView] {
        assert!(first_mistake(mistake).is_err(), "{mistake:?} isn't found");
    }
}
