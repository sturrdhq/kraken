r"""Pointers that are hard to see: in a struct with an open type, in a value that captured one, behind a lock, or behind a signature that doesn't tell that it is kept. Nothing here is
random. Each wrong program has a twin that has to be accepted, with other data or without the pointer.
  SEND  a value that hides a pointer goes into a task, a channel, a Mutex or a Shared
  MOVE  something goes into a task, a channel or a lock, or ends, while a pointer still leads to it
  LOCK  a pointer to what is locked is stored outside of the lock
  TYPES a pointer goes through generic structs, enums, methods, traits and iterators, with the types in the same file and in a second one
  SAYS  a signature leaves out that a pointer is kept. Here only the wrong program is written.
Usage: hiddenpointer.py <kraken> <out> [--quick[=TURN]]. With --quick, it takes about a tenth: each way and each type at least once, and all of SAYS. Another TURN takes others."""
import collections, concurrent.futures as cf, os, re, sys
from ask import ask
from jobs import JOBS

TOP = '''import "std/sync"
import { Mutex, Shared, Sender, Receiver } from "std/sync"
struct Box2[T] {
    v: T
    fn new(v: T) -> Box2[T] { return Box2(v: v) }
    fn into(self) -> T { return self.v }
}
struct View { v: &[int] }
struct Own { v: [int] }
struct Fun { f: fn() -> int }
struct Deep { a: Own, f: fn() -> int }
enum Maybe[T] { No, Yes(v: T) }
trait Sum { fn sum(&self) -> int }
impl Sum for View { fn sum(&self) -> int { return self.v[0] } }
impl Sum for Own { fn sum(&self) -> int { return self.v[0] } }
fn call(f: &mut fn()) { f() }
fn first(x: &[int]) -> int { return x[0] }
fn same[T](x: T) -> T { return x }
fn drop_[T](x: T) { }
fn start[T](x: T) { sync.spawn(|| drop_(x)) }
fn start1[T](x: T) { sync.spawn1(drop_[T], x) }
fn send_[T](x: T) { let c = sync.channel[T](1)
    let _ = c.sender.send(x) }
fn lock_[T](x: T) -> Mutex[T] { return sync.mutex(x) }
fn share_[T](x: T) -> Shared[T] { return sync.shared(x) }
fn to[T](s: &Sender[T], x: T) { let _ = s.send(x) }
struct Holder { p: &[int], n: int }
fn put(l: &mut [&[int]] from x, x: &[int]) { l.push(x) }
fn peek[T](m: &Shared[T]) -> &T from m { return m.get() }
fn inner[T](b: &Box2[Shared[T]]) -> &T from b { return b.v.get() }
fn len_(x: &[int]) -> int { return x.len() as int }
fn eat(x: [int]) -> int { return x[0] }
'''
# A value with a pointer to `xs`, and the same without one: what stands before it, the value and its type.
HIDDEN = {'&': ('', '&xs', '&[int]', '', '[1]', '[int]'), 'Box2[&]': ('', 'Box2.new(&xs)', 'Box2[&[int]]', '', 'Box2.new([1])', 'Box2[[int]]'), 'struct': ('', 'View(v: &xs)', 'View', '', 'Own(v: [1])', 'Own'),
 'enum': ('let e: Maybe[&[int]] = Maybe.Yes(v: &xs)\n', 'e', 'Maybe[&[int]]', 'let e: Maybe[[int]] = Maybe.Yes(v: [1])\n', 'e', 'Maybe[[int]]'), 'optional': ('let e: (&[int])? = &xs\n', 'e', '(&[int])?', 'let e: [int]? = [1]\n', 'e', '[int]?'), 'list': ('', '[&xs]', '[&[int]]', '', '[[1]]', '[[int]]'),
 'function value': ('let p = &xs\nlet f: fn() -> int = || p[0]\n', 'f', 'fn() -> int', 'let f: fn() -> int = || 1\n', 'f', 'fn() -> int'), 'function value, a struct': ('let p = &xs\nlet f: fn() -> int = || p[0]\n', 'Fun(f: f)', 'Fun', 'let f: fn() -> int = || 1\n', 'Fun(f: f)', 'Fun'),
 'direct': ('let p = &xs\n', 'Fun(f: || p[0])', 'Fun', '', 'Fun(f: || 1)', 'Fun'), 'deep': ('let p = View(v: &xs)\n', 'Deep(a: Own(v: [1]), f: || p.v[0])', 'Deep', '', 'Deep(a: Own(v: [1]), f: || 1)', 'Deep'),
 'list of functions': ('let p = &xs\nlet f: fn() -> int = || p[0]\n', '[f]', '[fn() -> int]', 'let f: fn() -> int = || 1\n', '[f]', '[fn() -> int]'), 'Box2 of a function': ('let p = &xs\nlet f: fn() -> int = || first(p)\n', 'Box2.new(f)', 'Box2[fn() -> int]', 'let f: fn() -> int = || 1\n', 'Box2.new(f)', 'Box2[fn() -> int]'),
 'through a function': ('let p = &xs\nlet f: fn() -> int = || p[0]\n', 'same(f)', 'fn() -> int', 'let f: fn() -> int = || 1\n', 'same(f)', 'fn() -> int'), 'function of a function': ('let p = &xs\nlet g: fn() -> int = || p[0]\nlet f: fn() -> int = || g()\n', 'f', 'fn() -> int', 'let g: fn() -> int = || 1\nlet f: fn() -> int = || g()\n', 'f', 'fn() -> int'),
 '&mut': ('', '&mut xs', '&mut [int]', '', '[1]', '[int]'), 'function that uses it itself, then used': ('let f: fn() -> int = || xs[0]\n', 'f', 'fn() -> int', 'let f: fn() -> int = || 1\n', 'f', 'fn() -> int'), 'map': ('', '[1: &xs]', '[int: &[int]]', '', '[1: [1]]', '[int: [int]]')}
# How it gets to another task. TY is its type.
SEND = {'spawn': 'let v: TY = VAL\nlet t = sync.spawn(|| drop_(v))', 'spawn, made in it': 'let t = sync.spawn(|| drop_(VAL))', 'spawn1': 'sync.spawn1(drop_[TY], VAL)', 'spawn_os1': 'sync.spawn_os1(drop_[TY], VAL)', 'generic start': 'start(VAL)', 'generic start1': 'start1(VAL)', 'generic channel': 'send_(VAL)',
 'channel': 'let c = sync.channel[TY](2)\nlet _ = c.sender.send(VAL)', 'try_send': 'let c = sync.channel[TY](2)\nc.sender.try_send(VAL) else err { return }', 'generic send': 'let c = sync.channel[TY](2)\nto(&c.sender, VAL)', 'mutex': 'let m = sync.mutex[TY](VAL)\nlet m2 = m.share()', 'generic mutex': 'let m = lock_(VAL)', 'shared': 'let m = sync.shared[TY](VAL)\nlet m2 = m.share()',
 'generic shared': 'let m = share_(VAL)', 'mutex of a list': 'let mut e_: [TY] = []\nlet m = sync.mutex(e_)\nm.update(|l| l.push(VAL))', 'mutex of a list, by a value': 'let mut e_: [TY] = []\nlet m = sync.mutex(e_)\nlet v: TY = VAL\nm.update(|l| l.push(v))', 'mutex of an optional': 'let e_: TY? = none\nlet m = sync.mutex(e_)\nm.update(|l| { *l = VAL })',
 'mutex, a loop': 'let mut e_: [TY] = []\nlet m = sync.mutex(e_)\nlet v: TY = VAL\nm.update_with(v, |l, x| l.push(x))', 'in a struct': 'let m = Box2.new(sync.mutex[TY](VAL))', 'spawn a result, short': 'let t = sync.spawn(|| VAL)'}
LISTS = 'let mut a = [1, 2]\nlet mut b = [3, 4]\nlet ys = [9]\n'
# How the pointer SRC is kept, and how it is read.
KEPT = {  # keep a pointer that is `p`, or lies in something | how it is read
 'variable': ('let p = SRC', 'print(p[0])'), 'list': ('let mut l: [&[int]] = []\nl.push(SRC)', 'print(l[0][0])'), 'struct': ('let mut h = Holder(p: &ys, n: 1)\nh.p = SRC', 'print(h.p[0])'), 'Box2': ('let h = Box2.new(SRC)', 'print(h.into()[0])'), 'function': ('let mut l: [&[int]] = []\nput(&mut l, SRC)', 'print(l[0][0])'),
 'loop, break': ('let mut p: &[int] = &ys\nfor i in 0..2 {\nif i == 0 {\nlet q = SRC\np = q\nbreak\n}\n}', 'print(p[0])'), 'branch': ('let p = if 1 < 2 { let q = SRC; q } else { &ys }', 'print(p[0])'), 'field of a Box2, in a call': ('let h = Box2.new(View(v: SRC))', 'print(h.v.v[0])'), 'optional': ('let o: (&[int])? = SRC', 'if let p = o { print(p[0]) }'), 'same': ('let p = same(SRC)', 'print(p[0])')}
# What stands before it, the pointer, what takes its data away, and the same with other data.
MOVE = {  # where the pointer leads | what ends it | the same with something else
 'a list, into a task': ('let c_ = 1', '&a', 'sync.spawn(|| eat(a))', 'sync.spawn(|| eat(b))'), 'a list, taken along': ('let c_ = 1', '&a', 'sync.spawn(|| len_(&a))', 'sync.spawn(|| len_(&b))'), 'a list, spawn1': ('let c_ = 1', '&a', 'sync.spawn1(drop_[[int]], a)', 'sync.spawn1(drop_[[int]], b)'), 'a list, generic start': ('let c_ = 1', '&a', 'start(a)', 'start(b)'),
 'a list, sent': ('let c = sync.channel[[int]](1)', '&a', 'let _ = c.sender.send(a)', 'let _ = c.sender.send(b)'), 'a list, into a mutex': ('let c_ = 1', '&a', 'let m = sync.mutex(a)', 'let m = sync.mutex(b)'), 'a list, into a lock': ('let m = sync.mutex([ys.copy()])', '&a', 'm.update(|l| l.push(a))', 'm.update(|l| l.push(b))'), 'a list, update_with': ('let m = sync.mutex([ys.copy()])', '&a', 'm.update_with(a, |l, x| l.push(x))', 'm.update_with(b, |l, x| l.push(x))'),
 'a list, into a shared': ('let c_ = 1', '&a', 'let m = share_(a)', 'let m = share_(b)'), 'a Box2, into a task': ('let x = Box2.new(a)\nlet y = Box2.new(b)', '&x.v', 'sync.spawn(|| eat(x.into()))', 'sync.spawn(|| eat(y.into()))'), 'a Shared, closed': ('let s = sync.shared(a)\nlet t = sync.shared(b)', 's.get()', 's.close()', 't.close()'), 'a Shared, into a task': ('let s = sync.shared(a)\nlet t = sync.shared(b)', 's.get()', 'sync.spawn(|| s.get()[0])', 'sync.spawn(|| t.get()[0])'),
 'a Shared, a new one': ('let mut s = sync.shared(a)\nlet mut t = sync.shared(b)', 's.get()', 's = sync.shared([7])', 't = sync.shared([7])'), 'a Shared, generic peek': ('let mut s = sync.shared(a)\nlet mut t = sync.shared(b)', 'peek(&s)', 's = sync.shared([7])', 't = sync.shared([7])'), 'a Shared in a Box2': ('let mut s = Box2.new(sync.shared(a))\nlet mut t = Box2.new(sync.shared(b))', 'inner(&s)', 's = Box2.new(sync.shared([7]))', 't = Box2.new(sync.shared([7]))'),
 'a Shared in a list, pop': ('let mut s = [sync.shared(a)]\nlet mut t = [sync.shared(b)]', 's[0].get()', 'let g = s.pop()', 'let g = t.pop()'), 'a Shared, share gone': ('let mut s = sync.shared(a)\nlet mut u = s.share()\nlet mut t = sync.shared(b)', 'u.get()', 'u = sync.shared([7])', 't = sync.shared([7])'), 'a Shared, moved to a function': ('let s = sync.shared(a)\nlet t = sync.shared(b)', 's.get()', 'drop_(s)', 'drop_(t)'),
 'what was received': ('let c = sync.channel[[int]](2)\nlet _ = c.sender.send(a)\nlet mut r = c.receiver.recv() else { return }', '&r', 'r = [7]', 'b = [7]'), 'what a task gave': ('let k = sync.spawn(|| a)\nlet mut r = k.wait()', '&r', 'r = [7]', 'b = [7]'), 'what the lock gave': ('let m = sync.mutex(a)\nlet mut r = m.with_lock(|x| (*x).copy())', '&r', 'sync.spawn(|| eat(r))', 'sync.spawn(|| eat(b))'), 'into catch_panic': ('let c_ = 1', '&a', 'let z = sync.catch_panic(|| eat(a))', 'let z = sync.catch_panic(|| eat(b))')}
# How the pointer `x` gets out of the lock.
LOCK = {'loop': 'm.update(|v| { for x in v { STORE } })', 'loop, break': 'm.update(|v| { for i in 0..2 { if i == 0 { let q = &v[0]\nlet x = &*q\nSTORE\nbreak } } })', 'direct': 'm.update(|v| { let x = &v[0]; STORE })', 'with_lock': 'let w_ = m.with_lock(|v| { let x = &v[0]\nSTORE\nreturn 1 })', 'branch': 'm.update(|v| { let x = if 1 < 2 { let q = &mut v[0]; &*q } else { &ys }; STORE })',
 'same': 'm.update(|v| { let x = same(&v[0]); STORE })', 'Box2': 'm.update(|v| { let x = Box2.new(&v[0]).into(); STORE })', 'an own closure': 'm.update(|v| { let x = &v[0]\ncall(|| { STORE }) })', 'update_with': 'm.update_with(1, |v, n| { let x = &v[0]; STORE })', 'when': 'm.update(|v| { when 1 < 2 { true { let x = &v[0]\nSTORE }\nfalse { } } })', 'let else': 'm.update(|v| { let none_: int? = none\nlet g = none_ else { let x = &v[0]\nSTORE\nreturn }\nprint(g) })'}
# Where it is stored: what stands before it, the statement, and how it is read.
STORED = {'variable': ('let mut p: &[int] = &ys', 'p = x', 'print(p[0])'), 'list': ('let mut l: [&[int]] = [&ys]', 'l.push(x)', 'print(l[0][0])'), 'function': ('let mut l: [&[int]] = [&ys]', 'put(&mut l, x)', 'print(l[0][0])'), 'struct': ('let mut h = Holder(p: &ys, n: 1)', 'h.p = x', 'print(h.p[0])'), 'through a &mut': ('let mut h = Holder(p: &ys, n: 1)\nlet w = &mut h', 'w.p = x', 'print(w.p[0])'), 'optional': ('let mut o: (&[int])? = none', 'o = x', 'if let p = o { print(p[0]) }'),
 'Box2': ('let mut h = Box2.new(&ys)', 'h.v = x', 'print(h.v[0])'), 'replace': ('let mut p: &[int] = &ys', 'let old = replace(&mut p, x)', 'print(p[0])')}
LIB = '''pub struct Box2[T] {
    pub v: T
    pub fn new(v: T) -> Box2[T] { return Box2(v: v) }
    pub fn into(self) -> T { return self.v }
    pub fn get(&self) -> &T { return &self.v }
    pub fn change(&mut self) -> &mut T { return &mut self.v }
    pub fn set(&mut self from v, v: T) { self.v = v }
    pub fn swap(&mut self from v, v: T) -> T { return replace(&mut self.v, v) }
    pub fn boxed(self) -> Box2[Box2[T]] { return Box2(v: self) }
    pub fn with[R](self, f: fn(T) -> R) -> R { return f(self.v) }
    pub fn give(self, to: &mut [T] from self) { to.push(self.v) }
}
pub struct Stack[T] {
    pub items: [T]
    pub fn new() -> Stack[T] { return Stack(items: []) }
    pub fn push(&mut self from x, x: T) { self.items.push(x) }
    pub fn pop(&mut self) -> T? { return self.items.pop() }
    pub fn top(&self) -> (&T)? { if self.items.len() == 0 { return none }
        return &self.items[0] }
    pub fn all(self) -> [T] { return self.items }
}
pub struct Pair[A, B] {
    pub a: A
    pub b: B
    pub fn turn(self) -> Pair[B, A] { return Pair(a: self.b, b: self.a) }
    pub fn first(self) -> A { return self.a }
}
pub enum Maybe[T] { No, Yes(v: T) }
pub fn yes[T](x: T) -> Maybe[T] { return Maybe.Yes(v: x) }
pub fn or_[T](m: Maybe[T], d: T) -> T from m, d { return when m { Yes(v) { v }
    No { d } } }
pub struct Walk[T] {
    pub list: &[T]
    pub at: usize
    pub fn next(&mut self) -> (&T)? { if self.at == self.list.len() { return none }
        self.at += 1
        return &self.list[self.at - 1] }
}
pub trait Look { fn look(&self) -> &[int] }
pub struct Eye { pub v: &[int] }
impl Look for Eye { fn look(&self) -> &[int] { return self.v } }
pub fn looked[L: Look](l: &L) -> &[int] { return l.look() }
pub fn move_[T](from_: &mut Stack[T], to: &mut Stack[T] from from_) { while true { let x = from_.pop() else { break }
    to.push(x) } }
pub fn last[T](xs: &[T]) -> &T { let mut p = &xs[0]
    for x in xs { p = x }
    return p }
pub fn found[T](xs: &mut [T]) -> &mut T { for x in xs { if 1 < 2 { let y = &mut *x
    return y } }
    return &mut xs[0] }
pub fn map_[A, B](xs: [A], f: fn(A) -> B) -> [B] { let mut out: [B] = []
    for x in xs { out.push(f(x)) }
    return out }
pub fn keep[T](l: &mut [T] from x, x: T) { l.push(x) }
pub fn both[T](a: &mut Box2[T] from b, b: &mut Box2[T] from a) { let t = replace(&mut a.v, b.v) }
'''
# How a pointer P of the type PT goes, until `p` leads to the same list. QO and QZ lead to others.
TYPES = {  # how a pointer P (& or &mut) travels, until `p` is a `&[int]` | what is read
 'new, into': 'let p: &[int] = Box2.new(P).into()', 'get': 'let b = Box2.new(P)\nlet p: &[int] = &**b.get()', 'get, kept': 'let b = Box2.new(P)\nlet p = b.get()', 'change': 'let mut b: Box2[PT] = Box2.new(QO)\n*b.change() = P\nlet p: &[int] = b.into()', 'set': 'let mut b: Box2[PT] = Box2.new(QO)\nb.set(P)\nlet p: &[int] = b.into()',
 'swap twice': 'let mut b: Box2[PT] = Box2.new(QO)\nlet o1 = b.swap(P)\nlet p: &[int] = b.swap(QZ)', 'swap, kept inside': 'let mut b: Box2[PT] = Box2.new(QO)\nlet o1 = b.swap(P)\nlet p: &[int] = b.into()', 'box in a box': 'let p: &[int] = Box2.new(P).boxed().into().into()', 'box in a box, get': 'let b = Box2.new(P).boxed()\nlet c = b.get()\nlet p: &[int] = &**c.get()',
 'with a closure': 'let p: &[int] = Box2.new(P).with(|x| x)', 'given to a list': 'let mut l: [PT] = []\nBox2.new(P).give(&mut l)\nlet p: &[int] = &*l[0]', 'stack': 'let mut s: Stack[PT] = Stack.new()\ns.push(P)\nlet p: &[int] = s.pop() else { return }', 'stack, top': 'let mut s: Stack[PT] = Stack.new()\ns.push(P)\nlet t = s.top() else { return }\nlet p: &[int] = &**t',
 'stack, all': 'let mut s: Stack[PT] = Stack.new()\ns.push(P)\nlet l = s.all()\nlet p: &[int] = &*l[0]', 'stack to stack': 'let mut s: Stack[PT] = Stack.new()\ns.push(P)\nlet mut z: Stack[PT] = Stack.new()\nmove_(&mut s, &mut z)\nlet p: &[int] = z.pop() else { return }', 'pair': 'let p: &[int] = Pair(a: P, b: 1).turn().turn().first()', 'pair, other side': 'let p: &[int] = Pair(a: 1, b: P).turn().first()',
 'enum': 'let p: &[int] = or_(yes(P), QO)', 'enum, when': 'let e = yes(P)\nlet p: &[int] = when e { Yes(v) { v }\nNo { return } }', 'walk': 'let l = [P]\nlet mut w = Walk(list: &l, at: 0)\nlet x = w.next() else { return }\nlet p: &[int] = &**x', 'walk, for': 'let l = [P]\nlet mut p: &[int] = &zs\nfor x in Walk(list: &l, at: 0) { p = &**x\nbreak }', 'trait': 'let b = Eye(v: P)\nlet p = b.look()', 'trait, generic': 'let b = Box2.new(Eye(v: P))\nlet p = looked(b.get())',
 'last': 'let l = [P]\nlet p: &[int] = &**last(&l)', 'found': 'let mut l = [P]\nlet p: &[int] = &**found(&mut l)', 'keep': 'let mut l: [PT] = []\nkeep(&mut l, P)\nlet p: &[int] = &*l[0]', 'function value': 'let f = |x: PT| Box2.new(x)\nlet p: &[int] = f(P).into()', 'method in a loop': 'let mut b: Box2[PT] = Box2.new(QO)\nfor i in 0..2 { if i == 0 { let q = P\nb.set(q)\nbreak } }\nlet p: &[int] = b.into()',
 'method in a branch': 'let p: &[int] = if 1 < 2 { let q = Box2.new(P); q.into() } else { &zs }', 'pointer to the box': 'let mut b: Box2[PT] = Box2.new(QO)\nlet w = &mut b\nw.set(P)\nlet p: &[int] = &*b.v', 'pointer to the box, change': 'let mut b: Box2[PT] = Box2.new(QO)\nif true { let w = &mut b\nlet c = w.change()\n*c = P }\nlet p: &[int] = &*b.v', 'a map of boxes': 'let mut m = [1: Box2.new(P)]\nlet p: &[int] = &*m[1].v', 'optional box': 'let o: Box2[PT]? = Box2.new(P)\nlet b = o else { return }\nlet p: &[int] = b.into()'}
# The functions, how `&xs` or a pointer to locked data is kept through them, and how it is read.
SAYS = {
'generic without from': ('fn keep[T](l: &mut [T], x: T) { l.push(x) }', 'let mut l: [&[int]] = []\nkeep(&mut l, &xs)', 'l[0][0]'),
'method without from': ('struct Box2[T] { v: T\nfn set(&mut self, v: T) { self.v = v } }', 'let mut b: Box2[&[int]] = Box2(v: &ys)\nb.set(&xs)', 'b.v[0]'),
'method of a generic, swap': ('struct Box2[T] { v: T\nfn swap(&mut self, o: &mut Box2[T]) { let t = replace(&mut self.v, o.v)\no.v = t } }', 'let mut b: Box2[&[int]] = Box2(v: &ys)\nif true { let mut c: Box2[&[int]] = Box2(v: &xs)\nb.swap(&mut c) }', 'b.v[0]'),
'result names the wrong one': ('fn one_[T](a: T, b: T) -> T from a { return b }', 'let p = one_(&ys, &xs)', 'p[0]'),
'trait says less': ('trait Put { fn put(&mut self, x: &[int]) }\nstruct S { p: &[int] }\nimpl Put for S { fn put(&mut self from x, x: &[int]) { self.p = x } }\nfn go[P: Put](s: &mut P, x: &[int]) { s.put(x) }', 'let mut s = S(p: &ys)\ngo(&mut s, &xs)', 's.p[0]'),
'trait says it, function not': ('trait Put { fn put(&mut self from x, x: &[int]) }\nstruct S { p: &[int] }\nimpl Put for S { fn put(&mut self from x, x: &[int]) { self.p = x } }\nfn go[P: Put](s: &mut P, x: &[int]) { s.put(x) }', 'let mut s = S(p: &ys)\ngo(&mut s, &xs)', 's.p[0]'),
'trait result from less': ('trait Get { fn get(&self, x: &[int]) -> &[int] from self }\nstruct S { p: &[int] }\nimpl Get for S { fn get(&self, x: &[int]) -> &[int] from self, x { return x } }\nfn go[P: Get](s: &P, x: &[int]) -> &[int] from s { return s.get(x) }', 'let s = S(p: &ys)\nlet p = go(&s, &xs)', 'p[0]'),
'function value loses from': ('fn keep(l: &mut [&[int]] from x, x: &[int]) { l.push(x) }', 'let f: fn(&mut [&[int]], &[int]) = keep\nlet mut l: [&[int]] = []\nf(&mut l, &xs)', 'l[0][0]'),
'function value of a generic': ('fn keep[T](l: &mut [T] from x, x: T) { l.push(x) }', 'let f = keep[&[int]]\nlet mut l: [&[int]] = []\nf(&mut l, &xs)', 'l[0][0]'),
'function parameter': ('fn keep(l: &mut [&[int]] from x, x: &[int]) { l.push(x) }\nfn go(f: fn(&mut [&[int]], &[int]), l: &mut [&[int]], x: &[int]) { f(l, x) }', 'let mut l: [&[int]] = []\ngo(keep, &mut l, &xs)', 'l[0][0]'),
'closure as parameter': ('fn go(f: fn(&mut [&[int]], &[int]), l: &mut [&[int]], x: &[int]) { f(l, x) }', 'let mut l: [&[int]] = []\ngo(|l, x| l.push(x), &mut l, &xs)', 'l[0][0]'),
'generic function parameter': ('fn go[T](f: fn(&mut [T], T), l: &mut [T], x: T) { f(l, x) }', 'let mut l: [&[int]] = []\ngo(|l, x| l.push(x), &mut l, &xs)', 'l[0][0]'),
'generic function parameter, stores a part': ('struct V { p: &[int] }\nfn go[A, B](f: fn(&mut A, B), a: &mut A, b: B) { f(a, b) }', 'let mut v = V(p: &ys)\ngo(|v, x| v.p = x, &mut v, &xs)', 'v.p[0]'),
'different types': ('struct V { p: &[int] }\nfn go[A, B](a: &mut A, b: B, f: fn(&mut A, B)) { f(a, b) }\nfn st(v: &mut V from x, x: &[int]) { v.p = x }', 'let mut v = V(p: &ys)\ngo(&mut v, &xs, st)', 'v.p[0]'),
'function in a struct': ('struct Do { f: fn(&mut [&[int]], &[int]) }\nfn keep(l: &mut [&[int]] from x, x: &[int]) { l.push(x) }', 'let d = Do(f: keep)\nlet mut l: [&[int]] = []\nd.f(&mut l, &xs)', 'l[0][0]'),
'result of a function value': ('fn second(a: &[int], b: &[int]) -> &[int] from b { return b }', 'let f: fn(&[int], &[int]) -> &[int] = second\nlet p = f(&ys, &xs)', 'p[0]'),
'generic result of a function value': ('fn use_[A, B, R](f: fn(A, B) -> R, a: A, b: B) -> R { return f(a, b) }', 'let p = use_(|a: &[int], b: &[int]| b, &ys, &xs)', 'p[0]'),
'generic, from only one': ('fn use_[A, B, R](f: fn(A, B) -> R, a: A, b: B) -> R from a { return f(a, b) }', 'let p = use_(|a: &[int], b: &[int]| b, &ys, &xs)', 'p[0]'),
'closure keeps it': ('fn each[T](xs: &[T], f: &mut fn(&T)) { for x in xs { f(x) } }', 'let l = [&xs]\nlet mut p: &[int] = &ys\neach(&l, |x| { p = *x })', 'p[0]'),
'closure keeps the parameter': ('fn each[T](xs: [T], f: &mut fn(&T)) { for x in &xs { f(x) } }', 'let mut p: &[int] = &ys\neach([[1, 2]], |x| { p = x })\nos = [4]', 'p[0]'),
'iterator of its own': ('struct It[T] { list: [T]\nat: usize\nfn next(&mut self) -> (&T)? { if self.at == self.list.len() { return none }\nself.at += 1\nreturn &self.list[self.at - 1] } }', 'let mut p: &[int] = &ys\nfor x in It(list: [[1], [2]], at: 0) { p = x }\nos = [4]', 'p[0]'),
'iterator that is changed': ('struct It[T] { list: [T]\nat: usize\nfn next(&mut self) -> (&T)? { if self.at == self.list.len() { return none }\nself.at += 1\nreturn &self.list[self.at - 1] } }', 'let mut it = It(list: [[1], [2]], at: 0)\nlet p = it.next() else { return }\nit.list = []', 'p[0]'),
'task gives a pointer': ('import "std/sync"\nfn give(x: [int]) -> &[int] { return &x }', 'let t = sync.spawn(|| give([1]))\nlet p = t.wait()', 'p[0]'),
'Task of a pointer': ('import "std/sync"', 'let t = sync.spawn(|| { let z = [1]\nreturn &z })\nlet p = t.wait()', 'p[0]'),
'static text, then own': ('import "std/sync"', 'let s = str("a")\nlet t = sync.spawn(|| s[0..1])\nlet p = t.wait()\nxs = [7]', 'p'),
'shared in a generic struct, moved': ('import "std/sync"\nimport { Shared } from "std/sync"\nstruct C[T] { s: Shared[T]\nfn look(&self) -> &T { return self.s.get() }\nfn into(self) -> Shared[T] { return self.s } }', 'let c = C(s: sync.shared([1, 2]))\nlet p = c.look()\nlet t = sync.spawn(|| c.into().get()[0])', 'p[0]'),
'lock in a generic struct': ('import "std/sync"\nimport { Mutex } from "std/sync"\nstruct C[T] { m: Mutex[T]\nfn with[R](&self, f: fn(&mut T) -> R) -> R { return self.m.with_lock(f) } }', 'let c = C(m: sync.mutex([1, 2]))\nlet p = c.with(|v| &*v)', 'p[0]'),
'lock in a generic function': ('import "std/sync"\nimport { Mutex } from "std/sync"\nfn with_[T, R](m: &Mutex[T], f: fn(&mut T) -> R) -> R { return m.with_lock(f) }', 'let m = sync.mutex([1, 2])\nlet p = with_(&m, |v| v[0..1])', 'p[0]'),
'lock, stored by a generic function': ('import "std/sync"\nimport { Mutex } from "std/sync"\nfn with_[T](m: &Mutex[T], f: &mut fn(&mut T)) { m.update(|v| f(v)) }', 'let m = sync.mutex([1, 2])\nlet mut p: &[int] = &ys\nwith_(&m, |v| { p = v })', 'p[0]'),
'lock, update_with a holder': ('import "std/sync"\nstruct V { p: &[int] }', 'let m = sync.mutex([1, 2])\nlet mut h = V(p: &ys)\nm.update_with(&mut h, |v, h| { h.p = v })', 'h.p[0]'),
'lock, update_with a generic': ('import "std/sync"\nimport { Mutex } from "std/sync"\nfn go[T, A](m: &Mutex[T], a: A, f: fn(&mut T, A)) { m.update_with(a, f) }\nstruct V { p: &[int] }', 'let m = sync.mutex([1, 2])\nlet mut h = V(p: &ys)\ngo(&m, &mut h, |v, h| { h.p = v })', 'h.p[0]'),
'catch_panic keeps it': ('import "std/sync"', 'let mut p: &[int] = &ys\nlet r = sync.catch_panic(|| { let z = [1]\np = &z\nreturn 1 })', 'p[0]'),
}
# What the compiler says about a pointer. A wrong program that is refused for a mistake in writing would look like a good one.
ABOUT = re.compile(r"while it is (mutably )?borrowed|shorter-lived borrow|(stores|store|can return|cannot return) a borrow|already moved|across tasks|a task can't give|closure can't (take .* along|store a pointer)"
                   r"|from a mutex lock|but the trait doesn't say that|type mismatch: expected .* found .* from ")
ALSO = {'catch_panic keeps it'}  # `catch_panic` takes a closure that can't change anything outside, so there is a second message


def programs():
    """The name of each one, whether it is wrong, and its files."""
    end = 'let _ = sync.wait_all(100)\n}\n'
    for v, both in HIDDEN.items():
        for w, how in SEND.items():
            for wrong in (True, False):
                before, value, ty = both[:3] if wrong else both[3:]; maybe = f'({ty})?' if ty.startswith(('&', 'fn(')) else f'{ty}?'
                # A closure that uses a list takes it along, which is fine. Then using it again is the mistake.
                again = 'print(xs[0])\n' if wrong and (v.startswith('function that uses') or w == 'spawn, made in it' and 'xs' in value and 'p' not in value) else ''
                yield f'{v}, {w}', wrong, {'main': TOP + 'fn main() {\nlet mut xs = [1, 2]\n' + before + how.replace('TY?', maybe).replace('TY', ty).replace('VAL', value) + '\n' + again + end}
    for m, (before, source, bad, good) in MOVE.items():
        for k, (keep, read) in KEPT.items():
            for wrong in (True, False): yield f'{m}, {k}', wrong, {'main': TOP + '\n'.join(['fn main() {', LISTS + before, keep.replace('SRC', source), bad if wrong else good, read, '}']) + '\n'}
    for l, how in LOCK.items():
        for k, (before, store, read) in STORED.items():
            for wrong in (True, False): yield f'lock, {l}, {k}', wrong, {'main': TOP + '\n'.join(['fn main() {', LISTS + 'let zs = [5]', 'let m = sync.mutex([a, b])', before, how.replace('STORE', store if wrong else re.sub(r'\bx\b', '&zs', store)), 'm.update(|v| v[0] = [7])', read, '}']) + '\n'}
    names = ', '.join(re.findall(r'^pub (?:struct|enum|trait|fn) (\w+)', LIB, re.M))
    for name, how in TYPES.items():
        for q, ty in (('&', '&[int]'), ('&mut ', '&mut [int]')):
            if name == 'stack to stack' and q != '&': continue   # the result of `pop` can lead to all of the stack, so the next `pop` is refused
            do = re.sub(r'\bP\b', q + 'xs', how.replace('QO', q + 'os').replace('QZ', q + 'os2').replace('PT', ty))
            for wrong in (True, False):
                main = '\n'.join(['fn main() {', 'let mut xs = [1, 2]', 'let mut os = [3]', 'let mut os2 = [4]', 'let zs = [5]', 'let mut ds = [6]', do, ('xs' if wrong else 'ds') + ' = [7, 8, 9]', 'print(p[0])', '}']) + '\n'
                yield f'{name}, {q}', wrong, {'main': LIB + main}
                yield f'{name}, {q}, two files', wrong, {'main': f'import {{ {names} }} from "lib"\n' + main, 'lib': LIB}
    for name, (top, do, read) in SAYS.items(): yield name, True, {'main': '\n'.join([top, 'fn main() {', 'let mut xs = [1, 2]', 'let mut os = [3]', 'let ys = [5]', do, *['xs = [7, 8, 9]'] * ('xs' in do and 'xs = ' not in do), f'print({read})', '}']) + '\n'}


def some(turn):
    """The names for --quick."""
    def pairs(A, B, before=''):
        """Each of `A` and each of `B` is in it, because this goes through the table from corner to corner, twice."""
        n = min(len(A), len(B)); return [f'{before}{a}, {b}' for i, a in enumerate(A) for j, b in enumerate(B) if (i - j + turn) % n in (0, n // 2)]
    ways = ['&', '&, two files', '&mut ', '&mut , two files']
    types = [f'{t}, {ways[(i + turn) % (2 if t == "stack to stack" else 4)]}' for i, t in enumerate(TYPES)]
    return {*pairs(HIDDEN, SEND), *pairs(MOVE, KEPT), *pairs(LOCK, STORED, 'lock, '), *types, *SAYS}


def main():
    kraken, out = sys.argv[1:3]; os.makedirs(out, exist_ok=True); jobs = list(programs()); count = collections.Counter(); problems = []
    if sys.argv[3:] and sys.argv[3].startswith('--quick'):
        names = some(int(sys.argv[3].partition('=')[2] or 0)); assert names <= {name for name, _, _ in jobs}; jobs = [x for x in jobs if x[0] in names]
    def check(job):
        i, (name, wrong, files) = job; at = os.path.join(out, f'h{i}'); os.makedirs(at, exist_ok=True)
        for f, text in files.items(): open(os.path.join(at, f + '.kr'), 'w').write(text)
        file = os.path.join(at, 'main.kr'); q, problem = ask(kraken, 'check', file); return name, wrong, file, problem, q is not None and q.returncode == 0, re.findall(r'^error: (.*)', q.stderr, re.M) if q else []
    with cf.ThreadPoolExecutor(JOBS) as pool:
        for name, wrong, file, problem, passed, found in pool.map(check, enumerate(jobs)):
            count[wrong] += passed
            if problem: problems.append(problem)
            elif wrong and passed: problems.append(f'WRONG PROGRAM ACCEPTED: {name}: {file}')
            elif wrong and not (any if name in ALSO else all)(ABOUT.search(e) for e in found or ['']): problems.append(f'REFUSED, BUT NOT FOR ITS POINTER: {name}: {file}: {found}')
            elif not wrong and not passed: problems.append(f'A CORRECT PROGRAM IS REFUSED: {name}: {file}: {found[0]}')
    print(f'{count[False]} of {sum(not w for _, w, _ in jobs)} correct programs were accepted, and {count[True]} of {sum(w for _, w, _ in jobs)} wrong ones')
    print('\n'.join(problems)); sys.exit(bool(problems))


if __name__ == '__main__': main()
