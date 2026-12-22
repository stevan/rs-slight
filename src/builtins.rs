//! Primitives. A builtin receives the machine, so it can change machine
//! state and not only return a value: `handle`, `perform` and `resume` are
//! ordinary first-class values, not special forms.

use std::cmp::Ordering;
use std::io::Write;

use crate::heap::{ADDR, CLOSURE, CONT, DICT, EXT, FLOAT, PAIR, RECORD, STR};
use crate::io::{Done, Request};
use crate::machine::{Fault, Step, Vm};
use crate::word::*;

/// Arity of a builtin that takes any number of arguments.
const ANY: usize = usize::MAX;

macro_rules! builtins {
    ($( $variant:ident $name:literal $arity:expr, $usage:literal, $doc:literal; )*) => {
        #[derive(Clone, Copy, PartialEq, Eq)]
        pub enum B { $( $variant ),* }
        /// (name, arity, which, usage, description). The position is the
        /// builtin's id. The last two are what the documentation browser
        /// shows, since a builtin has no Slight source.
        pub const BUILTINS: &[(&str, usize, B, &str, &str)] =
            &[ $( ($name, $arity, B::$variant, $usage, $doc) ),* ];
    };
}

builtins! {
    // math/
    Add "math/+" 2, "(math/+ a b)", "The sum of two numbers.";
    Sub "math/-" 2, "(math/- a b)", "a minus b.";
    Mul "math/*" 2, "(math/* a b)", "The product of two numbers.";
    Div "math//" 2, "(math// a b)", "a divided by b. The result is whole when it divides exactly, and a fraction otherwise.";
    Rem "math/%" 2, "(math/% a b)", "The remainder of a divided by b, with the sign of a.";
    Max "math/max" 2, "(math/max a b)", "The larger of two numbers.";
    Min "math/min" 2, "(math/min a b)", "The smaller of two numbers.";
    Pow "math/pow" 2, "(math/pow a b)", "a raised to the power b.";
    Abs "math/abs" 1, "(math/abs n)", "n without its sign.";
    Cos "math/cos" 1, "(math/cos n)", "The cosine of n radians.";
    Sin "math/sin" 1, "(math/sin n)", "The sine of n radians.";
    Tan "math/tan" 1, "(math/tan n)", "The tangent of n radians.";
    Exp "math/exp" 1, "(math/exp n)", "e raised to the power n.";
    Sqrt "math/sqrt" 1, "(math/sqrt n)", "The square root of n.";
    Ceil "math/ceil" 1, "(math/ceil n)", "The smallest whole number not below n.";
    Floor "math/floor" 1, "(math/floor n)", "The largest whole number not above n.";
    Round "math/round" 1, "(math/round n)", "The nearest whole number; a half rounds up.";
    Trunc "math/trunc" 1, "(math/trunc n)", "n with its fraction removed.";
    Rand "math/rand" 1, "(math/rand n)", "A random whole number from 0 up to but not including n.";
    Hex "math/hex" 1, "(math/hex string)", "The number written in hexadecimal in a string.";

    // str/
    Tilde "str/~" 2, "(str/~ a b)", "Two strings joined. Both must be strings; see str/concat for anything else.";
    Concat "str/concat" ANY, "(str/concat value ...)", "Every argument as text, joined. Strings are taken as they are; other values as they would be written.";
    StrJoin "str/join" 2, "(str/join separator list)", "The items of a list as text, with the separator between them.";
    StrLen "str/len" 1, "(str/len s)", "The number of characters in a string.";
    Substring "str/sub" 3, "(str/sub s start end)", "The characters from start up to but not including end. Positions count from 0 and are clamped to the string.";
    StrSplit "str/split" 2, "(str/split s separator)", "The pieces of a string between occurrences of the separator, as a list. An empty separator gives the characters.";
    StrSplitAt "str/split-at" 2, "(str/split-at s i)", "A list of two strings: the first i characters, and the rest.";
    StrSpliceAt "str/splice-at" 3, "(str/splice-at s i text)", "s with text inserted at position i. With () in place of text, s with the character before position i removed.";
    StrRepeat "str/repeat" 2, "(str/repeat s n)", "s repeated n times.";
    IndexOf "str/index-of" 2, "(str/index-of s part)", "The position of the first occurrence of part in s, or -1.";
    LastIndexOf "str/last-index-of" 2, "(str/last-index-of s part)", "The position of the last occurrence of part in s, or -1.";
    StartsWith "str/starts-with" 2, "(str/starts-with s part)", "Whether s begins with part.";
    EndsWith "str/ends-with" 2, "(str/ends-with s part)", "Whether s ends with part.";
    PadStart "str/pad-start" 3, "(str/pad-start s width fill)", "s made at least width characters long by repeating fill in front of it.";
    PadEnd "str/pad-end" 3, "(str/pad-end s width fill)", "s made at least width characters long by repeating fill after it.";
    Uc "str/uc" 1, "(str/uc s)", "s in upper case.";
    Lc "str/lc" 1, "(str/lc s)", "s in lower case.";
    FormatNum "str/format-num" ANY, "(str/format-num n width [fill])", "A number as text, padded in front to width characters with fill, or with spaces.";
    AstToStr "str/repr" 1, "(str/repr value)", "A value as it would be written in a program, as a string. Strings keep their quotes.";
    ToSym "str/to-sym" 1, "(str/to-sym s)", "The symbol whose name is the string s.";

    // cmp/
    NumEq "cmp/==" 2, "(cmp/== a b)", "Whether two numbers, two strings or two booleans are equal. Mixing kinds is an error; see cmp/eq? for any two values.";
    NumEqAlias "cmp/=" 2, "(cmp/= a b)", "The same as cmp/==.";
    NumNe "cmp/!=" 2, "(cmp/!= a b)", "Whether two numbers, two strings or two booleans differ.";
    Le "cmp/<=" 2, "(cmp/<= a b)", "Whether a comes before b or equals it. Numbers by size, strings by character, #false before #true.";
    Lt "cmp/<" 2, "(cmp/< a b)", "Whether a comes before b.";
    Ge "cmp/>=" 2, "(cmp/>= a b)", "Whether a comes after b or equals it.";
    Gt "cmp/>" 2, "(cmp/> a b)", "Whether a comes after b.";
    Eq "cmp/eq?" 2, "(cmp/eq? a b)", "Whether two values are the same: lists by their contents, strings and numbers by value, everything else by identity.";
    Ne "cmp/ne?" 2, "(cmp/ne? a b)", "Whether two values differ; the opposite of cmp/eq?.";
    Not "cmp/not" 1, "(cmp/not value)", "#true if the value is #false or (), and #false otherwise.";

    // type/
    TypeOf "type/of" 1, "(type/of value)", "The kind of a value, as a symbol: num str sym bool nil cons lambda builtin continuation dict address scheduler record class generic.";
    TypeClass "type/class" 1, "(type/class value)", "The name of a value's class: for a record the class it was made from, and for anything else what type/of gives.";
    TypeIs "type/is?" 2, "(type/is? value class)", "Whether a value's class is the one named, or inherits from it. Every value is of the class any; a pair and () are of the class list; anything that can be called is of the class function; every record is of the class record.";
    IsNil "type/nil?" 1, "(type/nil? value)", "Whether the value is (), the empty list.";
    IsAtom "type/atom?" 1, "(type/atom? value)", "Whether the value is neither a pair nor ().";
    IsList "type/list?" 1, "(type/list? value)", "Whether the value is a pair or ().";
    IsCons "type/cons?" 1, "(type/cons? value)", "Whether the value is a pair.";
    IsSym "type/sym?" 1, "(type/sym? value)", "Whether the value is a symbol.";
    IsStr "type/str?" 1, "(type/str? value)", "Whether the value is a string.";
    IsNum "type/num?" 1, "(type/num? value)", "Whether the value is a number.";
    IsBool "type/bool?" 1, "(type/bool? value)", "Whether the value is #true or #false.";
    IsLiteral "type/literal?" 1, "(type/literal? value)", "Whether the value is a number, a string or a boolean.";
    IsLambda "type/lambda?" 1, "(type/lambda? value)", "Whether the value is a function written in Slight.";
    IsBuiltin "type/builtin?" 1, "(type/builtin? value)", "Whether the value is a function supplied by the host.";
    IsCallable "type/callable?" 1, "(type/callable? value)", "Whether the value can be called: a lambda or a builtin.";
    IsContinuation "type/continuation?" 1, "(type/continuation? value)", "Whether the value is a continuation.";
    IsTrue "type/true?" 1, "(type/true? value)", "Whether the value is exactly #true.";
    IsFalse "type/false?" 1, "(type/false? value)", "Whether the value is exactly #false.";

    // list/
    Cons "list/cons" 2, "(list/cons first rest)", "A pair. With a list as rest, the list with first added at the front.";
    Car "list/car" 1, "(list/car pair)", "The first of a pair: the first item of a list.";
    Cdr "list/cdr" 1, "(list/cdr pair)", "The rest of a pair: a list without its first item.";
    Cadr "list/cadr" 1, "(list/cadr list)", "The second item of a list.";
    Cddr "list/cddr" 1, "(list/cddr list)", "A list without its first two items.";
    Caddr "list/caddr" 1, "(list/caddr list)", "The third item of a list.";
    List "list/list" ANY, "(list/list item ...)", "A list of the arguments.";

    // dict/
    DictGet "dict/get" 3, "(dict/get dict key default)", "The value stored under key, or default if there is none. Keys are integers, symbols or booleans; () is the empty dictionary.";
    DictPut "dict/put" 3, "(dict/put dict key value)", "A dictionary like dict but with value stored under key. dict itself is unchanged.";
    DictDel "dict/del" 2, "(dict/del dict key)", "A dictionary like dict but without key.";
    DictHas "dict/has?" 2, "(dict/has? dict key)", "Whether anything is stored under key.";
    DictKeys "dict/keys" 1, "(dict/keys dict)", "The keys of a dictionary, as a list.";

    // io/
    Print "io/print" ANY, "(io/print value ...)", "Write the arguments as text, then a newline. Strings are written without quotes.";
    Pprint "io/pprint" 1, "(io/pprint value)", "Write a value as it would appear in a program, then a newline.";
    Now "io/now" 0, "(io/now)", "Milliseconds since the start of 1970.";
    Localtime "io/localtime" 0, "(io/localtime)", "The date and time, in UTC, as a string.";
    IoSubmit "io/submit" 1, "(io/submit request)", "Start an operation and give its ticket at once. Requests: (sleep ms) (slurp path) (spew path data) (read-line) (next stream), and any the host program has added. A request that makes no sense gives (error payload) instead of a ticket. Used by the scheduler; programs call io/sleep and the like.";
    IoPoll "io/poll" 1, "(io/poll ms)", "The next finished operation of those started with io/submit, as (ticket result), waiting at most ms milliseconds; () if there is none. With () for ms, waits as long as any of them is outstanding. What a scheduler started is its own, and is not given here.";
    IoCancel "io/cancel" 1, "(io/cancel ticket)", "Lose interest in an operation. Gives the ticket.";
    IoPending "io/pending" 0, "(io/pending)", "How many operations are outstanding.";

    // code/
    Parse "code/parse" 1, "(code/parse string)", "The first form in a string, as data; () if there is none.";
    Eval "code/eval" 1, "(code/eval data)", "Evaluate data as a top-level form, so it may define globals. Code made this way is never reclaimed.";
    Load "code/load" 2, "(code/load name text)", "Evaluate the first form in a string as a top-level form, as code/eval does, and remember the string as its source under the given file name. So what it defines can be shown by sys/source, with any comment above it as documentation.";
    Reload "code/reload" 1, "(code/reload name)", "Evaluate the definition of a global again from its remembered source text. With sys/edit-source, this is how an edited definition takes effect.";
    Gensym "code/gensym" 0, "(code/gensym)", "A symbol different from every other.";

    // sys/: the running system, for tools such as the documentation browser
    SysGlobals "sys/globals" 0, "(sys/globals)", "The name of every global that has a value, aliases included, as a sorted list of symbols.";
    SysValue "sys/value" 1, "(sys/value name)", "The value of the global called name.";
    SysSource "sys/source" 1, "(sys/source name)", "Where a global was defined and the text of its definition, as (file line text); () for a builtin or anything with no source.";
    SysDoc "sys/doc" 1, "(sys/doc name)", "The documentation of a global: the comment above its definition, or for a builtin its usage and description. () if there is none.";
    SysAlias "sys/alias" 1, "(sys/alias name)", "The name this one is an alias of, or ().";
    SysPrivate "sys/private?" 1, "(sys/private? name)", "Whether the name was defined with defun- or define-.";
    SysSourceText "sys/source-text" 1, "(sys/source-text name)", "The definition of a global exactly as it is in its file, together with the comment above it; () if it has no source.";
    SysEditSource "sys/edit-source" 2, "(sys/edit-source name text)", "Replace the definition of a global, and the comment above it, with new text in the remembered copy of its file. The text must be one definition of the same name, with nothing after it but comments, and the definition must have a top-level form to itself. Nothing is evaluated and nothing is written to disk: follow with (code/reload name), with (sys/undo-edit name) if that fails, and io/spew. Gives (file text), the file's name and its whole new contents.";
    SysUndoEdit "sys/undo-edit" 1, "(sys/undo-edit name)", "Put back what the last sys/edit-source changed, if it was this global's definition: its text, and where everything after it is. For when code/reload then fails: the old definition is still the one running, and this makes its text the remembered one again. Gives #true, or #false if there was nothing to put back.";
    SysSourceFile "sys/source-file" 1, "(sys/source-file name)", "The path of the file on disk that the definition of a global was read from. () if it has no source, or its source is not a file: a library built into the program, or text given to code/load.";
    SysUsers "sys/users" 1, "(sys/users name)", "The globals whose definitions mention this one, under any of its names, as a sorted list of symbols. Found by reading their source, so a local variable of the same name counts too.";

    // err/

    // match/
    MatchFail "match/fail" 1, "(match/fail value)", "Raise (error no-match value). What a match does with a value that none of its patterns fits.";

    Raise "err/raise" 1, "(err/raise value)", "Raise (error raised value).";

    // rec/: records. See src/records.rs.
    RecDefine "rec/define" 3, "(rec/define name parent slots)", "A class of records: a name, the name of the class it inherits from or (), and a list of the names of its own slots, which come after those it inherits. Gives the class, a value that makes a record when called with a value for each slot in order. Defining a name again with other slots makes a new version of the class; records already made keep the old one.";
    RecGet "rec/get" 2, "(rec/get record slot)", "The value of a slot of a record.";
    RecWith "rec/with" ANY, "(rec/with record slot value ...)", "Another record of the same class, with those slots given those values. The record it is made from is not changed.";
    RecValues "rec/values" 1, "(rec/values record)", "The values of a record, as a list in the order of its slots.";
    RecSlots "rec/slots" 1, "(rec/slots class)", "The names of every slot of a class, inherited ones first. Takes a class, its name, or a record of it.";
    RecAncestors "rec/ancestors" 1, "(rec/ancestors class)", "The name of a class and of each class it inherits from, nearest first, ending in record and any. Takes a class, its name, or a record of it.";

    // gen/: generic functions. See src/records.rs.
    GenDefine "gen/define" 2, "(gen/define name n)", "The generic function of that name, which chooses a method by the classes of its first n arguments, from 1 to 4. Called with arguments no method is for, it raises (error no-method (name class ...)). Defined again, it keeps its methods.";
    GenAdd "gen/add" 3, "(gen/add generic classes function)", "Give a generic function a method for arguments of the classes named, one for each argument it chooses by; any is every class. It replaces a method for exactly those classes. The function is called with one argument before the others: the methods after it, for gen/next. Gives the generic function.";
    GenNext "gen/next" ANY, "(gen/next next argument ...)", "Call the next most specific method with these arguments. next is what a method was given as its first argument. With no method after it, raises (error no-next-method ()).";
    GenMethods "gen/methods" 1, "(gen/methods generic)", "The methods of a generic function, each as the list of class names it is for.";

    // ctl/
    Handle "ctl/handle" 2, "(ctl/handle thunk handler)", "Call thunk. If it performs, call (handler payload k) and give that as the result; k is the rest of what thunk had to do. If it never performs, give its value.";
    Perform "ctl/perform" 1, "(ctl/perform payload)", "Stop here and call the nearest handler with the payload and a continuation. Gives whatever the continuation is later resumed with.";
    Handled "ctl/handled?" 0, "(ctl/handled?)", "Whether any handler is installed around the caller, so that an effect performed here would be given to one. With none, performing ends the program.";
    Resume "ctl/resume" 2, "(ctl/resume k value)", "Carry on from where k was captured, giving value as the result of its perform. A continuation can be resumed once.";
    Trace "ctl/trace" 1, "(ctl/trace k)", "The calls waiting in a continuation that has not been resumed, innermost first, as a list of strings.";
    Apply "ctl/apply" 2, "(ctl/apply f arguments)", "Call f with the items of a list as its arguments.";

    // sched/: the host half of the process scheduler. See lib/Process.slight.
    SchedNew "sched/new" 1, "(sched/new share)", "A new scheduler. Its processes may each take share steps before the others have a turn, or with () run until they perform an effect. Internal to the process library.";
    SchedFree "sched/free" 1, "(sched/free s)", "Discard a scheduler. Internal to the process library.";
    SchedRun "sched/run" 1, "(sched/run s)", "Run processes until one performs an effect the host does not handle. Gives (pid effect k), or poll when I/O should be checked, or () when nothing can run. Internal to the process library.";
    SchedSpawn "sched/spawn" 3, "(sched/spawn s pid thunk)", "Register a process and queue it. Internal to the process library.";
    SchedWake "sched/wake" 4, "(sched/wake s pid k value)", "Queue a parked process at the back. Internal to the process library.";
    SchedResume "sched/resume" 4, "(sched/resume s pid k value)", "Queue a parked process at the front, so that it runs next. Internal to the process library.";
    SchedKill "sched/kill" 3, "(sched/kill s pid result)", "Forget a process, and send (exit pid result) to whatever monitors it. Internal to the process library.";
    SchedJoined "sched/joined?" 2, "(sched/joined? s pid)", "Whether proc/join-race, proc/join-any or proc/join-all is waiting for a process. Internal to the process library.";
    SchedSubmit "sched/submit" 2, "(sched/submit s request)", "As io/submit, for a scheduler's loop: the operation is that scheduler's, and only its sched/poll is given the result. Internal to the process library.";
    SchedPoll "sched/poll" 2, "(sched/poll s ms)", "As io/poll, for a scheduler's loop: the next finished operation of this scheduler's own, and with () for ms it waits only while one of its own is outstanding. Another scheduler's results are left for it. Gives #true when what finished was a timer set with proc/after, which has been dealt with. Internal to the process library.";
    SchedIsPid "sched/pid?" 1, "(sched/pid? value)", "Whether a value could be a pid: a whole number that is not negative. Internal to the process library.";
    SchedPreempt "sched/preempt" 0, "(sched/preempt)", "Stop the running process here, as if its time were up, and let the others go first. Unlike proc/yield it performs nothing, so handlers inside the process do not see it. Internal to the process library.";
    SchedTimers "sched/timers" 1, "(sched/timers s)", "How many timers are waiting to send, not counting those with nobody left to tell. Internal to the process library.";
}

impl Vm {
    /// `rev` is the argument list in reverse. It has a single owner, so its
    /// cells are freed as they are read.
    pub(crate) fn call_builtin(&mut self, id: u32, rev: Word) -> Step<()> {
        if id as usize >= BUILTINS.len() {
            // a host builtin: arguments in order, as a slice
            let (_, arity, f, _, _) = self.host_fns[id as usize - BUILTINS.len()];
            let mut args = Vec::new();
            let mut p = rev;
            while p != Word::NIL {
                args.push(self.heap.get(p, 0));
                let next = self.heap.get(p, 1);
                self.heap.free(p);
                p = next;
            }
            args.reverse();
            if arity.is_some_and(|n| n != args.len()) {
                return self.raise("arity", Word::builtin(id));
            }
            let value = f(self, &args)?;
            self.ret(value);
            return Ok(());
        }
        let (_, arity, which, _, _) = BUILTINS[id as usize];
        if which == B::List {
            // Reverse in place: each cell is freed and at once reused.
            let (mut out, mut p) = (Word::NIL, rev);
            while p != Word::NIL {
                let (item, next) = (self.heap.get(p, 0), self.heap.get(p, 1));
                self.heap.free(p);
                out = self.cons(item, out);
                p = next;
            }
            self.ret(out);
            return Ok(());
        }
        let mut n = self.list_len(rev);
        if arity != ANY && n != arity {
            return self.raise("arity", Word::builtin(id));
        }
        let mut fixed = [Word::NIL; 4];
        let mut many = if arity == ANY { vec![Word::NIL; n] } else { Vec::new() };
        let mut p = rev;
        while p != Word::NIL {
            n -= 1;
            let item = self.heap.get(p, 0);
            if arity == ANY {
                many[n] = item;
            } else {
                fixed[n] = item;
            }
            let next = self.heap.get(p, 1);
            self.heap.free(p);
            p = next;
        }
        let [x, y, z, w] = fixed;
        let value = match which {
            B::Add | B::Sub | B::Mul if x.is_int() && y.is_int() => {
                let (i, j) = (x.as_int() as i64, y.as_int() as i64);
                let r = match which {
                    B::Add => i + j,
                    B::Sub => i - j,
                    _ => i * j,
                };
                self.number(r as f64) // a result too big for an integer becomes a float
            }
            B::Add | B::Sub | B::Mul | B::Div | B::Rem | B::Max | B::Min | B::Pow => {
                let (a, b) = (self.want_num(x)?, self.want_num(y)?);
                self.number(match which {
                    B::Add => a + b,
                    B::Sub => a - b,
                    B::Mul => a * b,
                    B::Div => a / b,
                    B::Rem => a % b,
                    B::Max => a.max(b),
                    B::Min => a.min(b),
                    _ => a.powf(b),
                })
            }
            B::Abs | B::Cos | B::Sin | B::Tan | B::Exp | B::Sqrt | B::Ceil | B::Floor | B::Round | B::Trunc => {
                let a = self.want_num(x)?;
                self.number(match which {
                    B::Abs => a.abs(),
                    B::Cos => a.cos(),
                    B::Sin => a.sin(),
                    B::Tan => a.tan(),
                    B::Exp => a.exp(),
                    B::Sqrt => a.sqrt(),
                    B::Ceil => a.ceil(),
                    B::Floor => a.floor(),
                    B::Round => (a + 0.5).floor(),
                    _ => a.trunc(),
                })
            }
            B::Rand => {
                let a = self.want_num(x)?;
                // xorshift64
                self.rng ^= self.rng << 13;
                self.rng ^= self.rng >> 7;
                self.rng ^= self.rng << 17;
                let unit = (self.rng >> 11) as f64 / (1u64 << 53) as f64;
                self.number((unit * a).floor())
            }
            B::Hex => {
                let s = self.want_str(x)?;
                match i64::from_str_radix(&s, 16) {
                    Ok(n) => self.number(n as f64),
                    Err(_) => return self.raise("not-hex", x),
                }
            }
            B::FormatNum => {
                // (format-num n width [fill])
                if many.len() < 2 || many.len() > 3 {
                    return self.raise("arity", Word::builtin(id));
                }
                self.want_num(many[0])?;
                let width = self.want_index(many[1])?;
                let fill = if many.len() == 3 { self.want_str(many[2])? } else { " ".into() };
                let text = pad(&self.display(many[0]), width, &fill, true);
                self.heap.alloc_str(&text)
            }

            B::Tilde => {
                let text = self.want_str(x)? + &self.want_str(y)?;
                self.heap.alloc_str(&text)
            }
            B::Uc | B::Lc => {
                let s = self.want_str(x)?;
                self.heap.alloc_str(&if which == B::Uc { s.to_uppercase() } else { s.to_lowercase() })
            }
            B::Concat => {
                let text: String = many.iter().map(|&w| self.display(w)).collect();
                self.heap.alloc_str(&text)
            }
            B::StrJoin => {
                let sep = self.want_str(x)?;
                let parts: Vec<String> = self.want_list(y)?.iter().map(|&w| self.display(w)).collect();
                self.heap.alloc_str(&parts.join(&sep))
            }
            B::Substring => {
                let chars: Vec<char> = self.want_str(x)?.chars().collect();
                let a = self.want_index(y)?.min(chars.len());
                let b = self.want_index(z)?.min(chars.len());
                let text: String = chars[a.min(b)..a.max(b)].iter().collect();
                self.heap.alloc_str(&text)
            }
            B::StrSpliceAt => {
                // Insert a string at an index, or with () delete the
                // character before it.
                let chars: Vec<char> = self.want_str(x)?.chars().collect();
                let at = self.want_index(y)?;
                let mut text: String;
                if z == Word::NIL {
                    text = chars.iter().enumerate().filter(|(i, _)| i + 1 != at).map(|(_, c)| c).collect();
                } else {
                    let insert = self.want_str(z)?;
                    text = chars.iter().take(at).collect();
                    text.extend(std::iter::repeat_n(' ', at.saturating_sub(chars.len())));
                    text.push_str(&insert);
                    text.extend(chars.iter().skip(at));
                }
                self.heap.alloc_str(&text)
            }
            B::StrSplitAt => {
                let s = self.want_str(x)?;
                let at = self.want_index(y)?;
                if s.is_empty() {
                    Word::NIL
                } else {
                    let cut = s.char_indices().nth(at).map_or(s.len(), |(i, _)| i);
                    let left = self.heap.alloc_str(&s[..cut]);
                    let right = self.heap.alloc_str(&s[cut..]);
                    self.list(PAIR, &[left, right])
                }
            }
            B::IndexOf | B::LastIndexOf => {
                let (s, needle) = (self.want_str(x)?, self.want_str(y)?);
                let found = if which == B::IndexOf { s.find(&needle) } else { s.rfind(&needle) };
                match found {
                    Some(byte) => Word::int(s[..byte].chars().count() as i32).unwrap(),
                    None => Word::int(-1).unwrap(),
                }
            }
            B::StartsWith | B::EndsWith => {
                let (s, t) = (self.want_str(x)?, self.want_str(y)?);
                Word::bool(if which == B::StartsWith { s.starts_with(&t) } else { s.ends_with(&t) })
            }
            B::PadEnd | B::PadStart => {
                let (s, width, fill) = (self.want_str(x)?, self.want_index(y)?, self.want_str(z)?);
                // at most this many bytes: every character of the padding
                // as long as the longest in the fill
                let widest = fill.chars().map(char::len_utf8).max().unwrap_or(0);
                if !self.heap.text_fits(s.len().saturating_add(width.saturating_mul(widest))) {
                    return self.raise("too-long", y);
                }
                self.heap.alloc_str(&pad(&s, width, &fill, which == B::PadStart))
            }
            B::StrRepeat => {
                let (s, times) = (self.want_str(x)?, self.want_index(y)?);
                // checked before it is built: the text of a few characters
                // a thousand million times over is more than there is room
                // for, and asking for it must not end the program
                if !self.heap.text_fits(s.len().saturating_mul(times)) {
                    return self.raise("too-long", y);
                }
                self.heap.alloc_str(&s.repeat(times))
            }
            B::StrSplit => {
                let (s, sep) = (self.want_str(x)?, self.want_str(y)?);
                let parts: Vec<String> = if s.is_empty() {
                    Vec::new()
                } else if sep.is_empty() {
                    s.chars().map(String::from).collect()
                } else {
                    s.split(&sep).map(String::from).collect()
                };
                let items: Vec<Word> = parts.iter().map(|p| self.heap.alloc_str(p)).collect();
                self.list(PAIR, &items)
            }
            B::StrLen => {
                let n = self.want_str(x)?.chars().count();
                Word::int(n as i32).unwrap()
            }

            B::NumEq | B::NumEqAlias | B::NumNe | B::Le | B::Lt | B::Ge | B::Gt => {
                let Some(order) = self.compare(x, y) else {
                    let pair = self.list(PAIR, &[x, y]);
                    return self.raise("not-comparable", pair);
                };
                Word::bool(match which {
                    B::NumEq | B::NumEqAlias => order == Some(Ordering::Equal),
                    B::NumNe => order != Some(Ordering::Equal),
                    B::Le => matches!(order, Some(Ordering::Less | Ordering::Equal)),
                    B::Lt => order == Some(Ordering::Less),
                    B::Ge => matches!(order, Some(Ordering::Greater | Ordering::Equal)),
                    _ => order == Some(Ordering::Greater),
                })
            }
            B::Eq => Word::bool(self.equal(x, y)),
            B::Ne => Word::bool(!self.equal(x, y)),

            B::IsNil => Word::bool(x == Word::NIL),
            B::IsAtom => Word::bool(x != Word::NIL && !self.heap.is(x, PAIR)),
            B::IsList => Word::bool(x == Word::NIL || self.heap.is(x, PAIR)),
            B::IsCons => Word::bool(self.heap.is(x, PAIR)),
            B::IsSym => Word::bool(x.as_imm(SUB_SYM).is_some()),
            B::IsStr => Word::bool(self.heap.is(x, STR)),
            B::IsNum => Word::bool(self.is_num(x)),
            B::IsBool => Word::bool(x == Word::TRUE || x == Word::FALSE),
            B::IsLiteral => {
                Word::bool(self.is_num(x) || self.heap.is(x, STR) || x == Word::TRUE || x == Word::FALSE)
            }
            B::IsLambda => Word::bool(self.heap.is(x, CLOSURE)),
            B::IsBuiltin => Word::bool(x.as_imm(SUB_BUILTIN).is_some()),
            B::IsCallable => Word::bool(
                self.heap.is(x, CLOSURE)
                    || x.as_imm(SUB_BUILTIN).is_some()
                    || x.as_imm(SUB_GENERIC).is_some()
                    || x.as_imm(SUB_CLASS).is_some(),
            ),
            B::IsContinuation => Word::bool(self.heap.is(x, CONT)),
            B::IsTrue => Word::bool(x == Word::TRUE),
            B::IsFalse => Word::bool(x == Word::FALSE),
            B::TypeOf => {
                let name = if self.is_num(x) {
                    "num"
                } else if x == Word::NIL {
                    "nil"
                } else if x == Word::TRUE || x == Word::FALSE {
                    "bool"
                } else if x.as_imm(SUB_SYM).is_some() {
                    "sym"
                } else if x.as_imm(SUB_BUILTIN).is_some() {
                    "builtin"
                } else if x.as_imm(SUB_SCHED).is_some() {
                    "scheduler"
                } else if x.as_imm(SUB_GENERIC).is_some() {
                    "generic"
                } else if x.as_imm(SUB_CLASS).is_some() {
                    "class"
                } else if !x.is_cell() {
                    "unknown"
                } else {
                    match self.heap.kind(x) {
                        PAIR => "cons",
                        STR => "str",
                        CLOSURE => "lambda",
                        CONT => "continuation",
                        DICT => "dict",
                        ADDR => "address",
                        RECORD => "record",
                        _ => "unknown",
                    }
                };
                Word::sym(self.intern(name))
            }
            B::Not => Word::bool(!x.truthy()),

            B::Cons => self.cons(x, y),
            B::Car => self.want_pair(x, 0)?,
            B::Cdr => self.want_pair(x, 1)?,
            B::Cadr => {
                let rest = self.want_pair(x, 1)?;
                self.want_pair(rest, 0)?
            }
            B::Cddr => {
                let rest = self.want_pair(x, 1)?;
                self.want_pair(rest, 1)?
            }
            B::Caddr => {
                let rest = self.want_pair(x, 1)?;
                let rest = self.want_pair(rest, 1)?;
                self.want_pair(rest, 0)?
            }
            B::List => unreachable!(),

            B::DictGet => {
                let key = self.want_key(x, y)?;
                match self.dict_find(x, key) {
                    Word::UNBOUND => z,
                    found => found,
                }
            }
            B::DictHas => {
                let key = self.want_key(x, y)?;
                Word::bool(self.dict_find(x, key) != Word::UNBOUND)
            }
            B::DictPut => {
                let key = self.want_key(x, y)?;
                self.dict_put(x, key, z)
            }
            B::DictDel => {
                let key = self.want_key(x, y)?;
                self.dict_del(x, key)
            }
            B::DictKeys => {
                self.want_key(x, Word::NIL)?;
                let mut keys = Vec::new();
                self.dict_keys(x, 0, 0, &mut keys);
                keys.sort_by_key(|w| w.0);
                self.list(PAIR, &keys)
            }

            B::IoSubmit => self.io_submit(0, x),
            B::IoPoll => self.io_poll(0, x)?,
            B::SchedSubmit => {
                let owner = self.sched_serial_of(x)?;
                self.io_submit(owner, y)
            }
            B::SchedPoll => {
                let owner = self.sched_serial_of(x)?;
                self.io_poll(owner, y)?
            }
            B::IoCancel => {
                let ticket = self.want_index(x)?;
                self.io.cancel(ticket as u32);
                x
            }
            B::IoPending => Word::int(self.io.pending() as i32).unwrap(),
            B::Now => {
                // milliseconds since 1970
                let ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0.0, |d| d.as_millis() as f64);
                self.number(ms)
            }
            B::Localtime => {
                let secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                self.heap.alloc_str(&crate::io::utc_string(secs))
            }

            B::Print => {
                let text: String = many.iter().map(|&w| self.display(w)).collect();
                let _ = writeln!(self.out, "{text}");
                Word::NIL
            }
            B::Pprint => {
                let text = self.show(x);
                let _ = writeln!(self.out, "{text}");
                Word::NIL
            }
            B::AstToStr => {
                let text = self.show(x);
                self.heap.alloc_str(&text)
            }
            B::SysGlobals => {
                let mut names: Vec<u32> = self
                    .global_ids
                    .iter()
                    .filter(|&(_, &slot)| self.globals[slot as usize] != Word::UNBOUND)
                    .map(|(&name, _)| name)
                    .collect();
                names.sort_by(|a, b| self.symbols[*a as usize].cmp(&self.symbols[*b as usize]));
                let names: Vec<Word> = names.into_iter().map(Word::sym).collect();
                self.list(PAIR, &names)
            }
            B::SysUndoEdit => {
                let Some(name) = x.as_imm(SUB_SYM) else {
                    return self.raise("not-a-symbol", x);
                };
                match self.edit_undo.take_if(|undo| undo.name == name) {
                    None => Word::bool(false),
                    Some(undo) => {
                        self.files[undo.file as usize].1.replace_range(undo.top..undo.top + undo.len, &undo.old);
                        for (other, span) in undo.spans {
                            self.defs.insert(other, span);
                        }
                        self.lines[..undo.lines.len()].copy_from_slice(&undo.lines);
                        Word::bool(true)
                    }
                }
            }
            B::SysEditSource => {
                // Whatever the last edit was, it stands from here on.
                self.edit_undo = None;
                let Some(name) = x.as_imm(SUB_SYM) else {
                    return self.raise("not-a-symbol", x);
                };
                let text = self.want_str(y)?;
                let text = text.trim_end();
                let Some((file, top, _, end)) = self.definition_range(name) else {
                    return self.raise("no-source", x);
                };
                // The new text must start with a definition of the same name.
                let mut reader = crate::reader::Reader::new(text);
                let form_start = reader.next_start();
                let datum = reader.next(self);
                self.datum_lines.clear();
                let form_end = reader.offset();
                let after = reader.next_start();
                let datum = match datum {
                    Ok(Some(datum)) => datum,
                    Ok(None) => return self.raise("not-a-definition", x),
                    Err(message) => {
                        let message = self.heap.alloc_str(&message);
                        return self.raise("syntax", message);
                    }
                };
                let sp = self.special;
                let parts = self.as_list(datum).unwrap_or_default();
                let defines = parts.first().and_then(|w| w.as_imm(SUB_SYM)).is_some_and(|head| {
                    [
                        sp.define,
                        sp.defun,
                        sp.define_private,
                        sp.defun_private,
                        sp.alias,
                        sp.defrecord,
                        sp.defrecord_private,
                        sp.defgeneric,
                        sp.defgeneric_private,
                    ]
                    .contains(&head)
                });
                if !defines || parts.get(1).and_then(|w| w.as_imm(SUB_SYM)) != Some(name) {
                    return self.raise("not-a-definition-of", x);
                }
                // Only the first form would be evaluated. Anything after it
                // would go into the file unread.
                if after < text.len() {
                    let rest = text[after..].lines().next().unwrap_or("");
                    let rest = self.heap.alloc_str(rest);
                    return self.raise("text-after-definition", rest);
                }
                // Definitions made by one top-level form, as in
                // (do (define a 1) (define b 2)), each have the whole form
                // as their text. Replacing it for one would leave the
                // others pointing into text that has gone.
                let shared = self.defs.iter().any(|(&other, span)| {
                    other != name && span.0 == file && (span.1 as usize) < end && (span.2 as usize) > top
                });
                if shared {
                    return self.raise("shares-its-form", x);
                }
                self.edit_undo = Some(crate::debug::EditUndo {
                    name,
                    file,
                    top,
                    len: text.len(),
                    old: self.files[file as usize].1[top..end].to_string(),
                    spans: self.defs.iter().filter(|(_, span)| span.0 == file).map(|(&other, &span)| (other, span)).collect(),
                    lines: self.lines.clone(),
                });
                // Splice it into the file's text, and move everything after it.
                let old = &self.files[file as usize].1;
                let last_line = old[..end].matches('\n').count() as u32 + 1;
                let line_delta = text.matches('\n').count() as i64 - old[top..end].matches('\n').count() as i64;
                self.shift_lines(file, last_line, line_delta);
                let delta = text.len() as i64 - (end - top) as i64;
                for (&other, span) in self.defs.iter_mut() {
                    if span.0 == file && other != name && span.1 as usize >= end {
                        span.1 = (span.1 as i64 + delta) as u32;
                        span.2 = (span.2 as i64 + delta) as u32;
                    }
                }
                self.defs.insert(name, (file, (top + form_start) as u32, (top + form_end) as u32));
                let contents = &mut self.files[file as usize].1;
                contents.replace_range(top..end, text);
                let (file_name, contents) = self.files[file as usize].clone();
                let items = [self.heap.alloc_str(&file_name), self.heap.alloc_str(&contents)];
                self.list(PAIR, &items)
            }
            B::Reload => {
                let Some(name) = x.as_imm(SUB_SYM) else {
                    return self.raise("not-a-symbol", x);
                };
                let Some(&(file, start, end)) = self.defs.get(&name) else {
                    return self.raise("no-source", x);
                };
                let (file_name, contents) = self.files[file as usize].clone();
                let line = contents[..start as usize].matches('\n').count() as u32 + 1;
                let current = self.sources.last().map(|(_, n, f)| (n.clone(), *f));
                self.begin_source(&file_name, file);
                let datum = crate::reader::Reader::new(&contents[start as usize..end as usize]).from_line(line).next(self);
                self.cur_form = Some((file, start, end));
                let code = datum.and_then(|d| d.map(|d| self.resolve_top(d)).transpose());
                self.cur_form = None;
                self.datum_lines.clear();
                if let Some((n, f)) = current {
                    self.begin_source(&n, f);
                }
                match code {
                    Ok(Some(code)) => {
                        self.eval_code(code);
                        return Ok(());
                    }
                    Ok(None) => Word::NIL,
                    Err(message) => {
                        let message = self.heap.alloc_str(&message);
                        return self.raise("syntax", message);
                    }
                }
            }
            B::SysValue
            | B::SysSource
            | B::SysSourceText
            | B::SysSourceFile
            | B::SysDoc
            | B::SysAlias
            | B::SysPrivate
            | B::SysUsers => {
                let Some(name) = x.as_imm(SUB_SYM) else {
                    return self.raise("not-a-symbol", x);
                };
                match which {
                    B::SysValue => match self.global_ids.get(&name).map(|&slot| self.globals[slot as usize]) {
                        Some(value) if value != Word::UNBOUND => value,
                        _ => return self.raise("unbound", x),
                    },
                    B::SysAlias => self.aliases.get(&name).map_or(Word::NIL, |&target| Word::sym(target)),
                    B::SysPrivate => Word::bool(self.private.contains(&name)),
                    B::SysSourceText => match self.definition_range(name) {
                        None => Word::NIL,
                        Some((file, top, _, end)) => {
                            let text = self.files[file as usize].1[top..end].to_string();
                            self.heap.alloc_str(&text)
                        }
                    },
                    B::SysSourceFile => match self.defs.get(&name) {
                        Some(&(file, _, _)) if self.on_disk.contains(&file) => {
                            let path = self.files[file as usize].0.clone();
                            self.heap.alloc_str(&path)
                        }
                        _ => Word::NIL,
                    },
                    B::SysUsers => {
                        let users: Vec<Word> = self.users(name).into_iter().map(Word::sym).collect();
                        self.list(PAIR, &users)
                    }
                    B::SysSource => match self.definition(name) {
                        None => Word::NIL,
                        Some((file, line, text, _)) => {
                            let items = [self.heap.alloc_str(&file), Word::int(line as i32).unwrap(), self.heap.alloc_str(&text)];
                            self.list(PAIR, &items)
                        }
                    },
                    _ => {
                        let doc = match self.definition(name) {
                            Some((_, _, _, doc)) => doc,
                            None => self.builtin_doc(name),
                        };
                        match doc {
                            Some(doc) if !doc.is_empty() => self.heap.alloc_str(&doc),
                            _ => Word::NIL,
                        }
                    }
                }
            }
            B::ToSym => {
                let name = self.want_str(x)?;
                Word::sym(self.intern(&name))
            }
            B::Gensym => {
                self.gensyms += 1;
                Word::sym(self.intern(&format!("#:{}", self.gensyms)))
            }
            B::Apply => {
                let args = self.want_list(y)?;
                return self.apply_values(x, &args);
            }
            B::RecDefine => self.rec_define(x, y, z)?,
            B::RecGet => self.rec_get(x, y)?,
            B::RecWith => self.rec_with(&many)?,
            B::RecValues => self.rec_values(x)?,
            B::RecSlots => self.rec_slots(x)?,
            B::RecAncestors => self.rec_ancestors(x)?,
            B::TypeClass => Word::sym(self.class_name_of(x)),
            B::TypeIs => self.type_is(x, y)?,
            B::GenDefine => self.gen_define(x, y)?,
            B::GenAdd => self.gen_add(x, y, z)?,
            B::GenMethods => self.gen_methods(x)?,
            B::GenNext => return self.gen_next(&many),
            B::Parse => {
                // The first form in a string, as data; () if there is none.
                let text = self.want_str(x)?;
                let datum = crate::reader::Reader::new(&text).next(self);
                self.datum_lines.clear();
                match datum {
                    Ok(datum) => datum.unwrap_or(Word::NIL),
                    Err(message) => {
                        let message = self.heap.alloc_str(&message);
                        return self.raise("syntax", message);
                    }
                }
            }
            B::Load => {
                let (name, text) = (self.want_str(x)?, self.want_str(y)?);
                let current = self.sources.last().map(|(_, n, f)| (n.clone(), *f));
                // the text is kept if it defines anything
                let file = self.files.len() as u32;
                self.files.push((name.clone(), String::new()));
                self.begin_source(&name, file);
                let mut reader = crate::reader::Reader::new(&text);
                let start = reader.next_start();
                let datum = reader.next(self);
                self.def_recorded = false;
                self.cur_form = Some((file, start as u32, reader.offset() as u32));
                let code = datum.and_then(|d| d.map(|d| self.resolve_top(d)).transpose());
                self.cur_form = None;
                self.datum_lines.clear();
                if self.def_recorded {
                    self.files[file as usize].1 = text;
                }
                if let Some((n, f)) = current {
                    self.begin_source(&n, f);
                }
                match code {
                    Ok(Some(code)) => {
                        self.eval_code(code);
                        return Ok(());
                    }
                    Ok(None) => Word::NIL,
                    Err(message) => {
                        let message = self.heap.alloc_str(&message);
                        return self.raise("syntax", message);
                    }
                }
            }
            B::Eval => {
                // Evaluate data as a top-level form, so it may define things.
                // The code this makes is permanent: it is never reclaimed.
                let current = self.sources.last().map(|(_, name, f)| (name.clone(), *f));
                self.begin_source("<eval>", crate::debug::NO_FILE);
                let code = self.resolve_top(x);
                if let Some((name, f)) = current {
                    self.begin_source(&name, f);
                }
                match code {
                    Ok(code) => {
                        self.eval_code(code);
                        return Ok(());
                    }
                    Err(message) => {
                        let message = self.heap.alloc_str(&message);
                        return self.raise("syntax", message);
                    }
                }
            }
            B::MatchFail => return self.raise("no-match", x),
            B::Raise => {
                let kind = Word::sym(self.intern("raised"));
                let payload = self.list(PAIR, &[Word::sym(self.special.error), kind, x]);
                return Err(Fault::Raise(payload));
            }

            B::SchedNew => self.sched_new(x)?,
            B::SchedFree => self.sched_free(x)?,
            B::SchedRun => return self.sched_run(x),
            B::SchedSpawn => self.sched_spawn(x, y, z)?,
            B::SchedWake => self.sched_enqueue(x, y, z, w, false)?,
            B::SchedResume => self.sched_enqueue(x, y, z, w, true)?,
            B::SchedKill => self.sched_kill(x, y, z)?,
            B::SchedPreempt => return self.preempt(Word::NIL),
            B::SchedTimers => self.sched_timers(x)?,
            B::SchedIsPid => self.sched_is_pid(x),
            B::Handled => Word::bool(self.m != Word::NIL),
            B::SchedJoined => self.sched_joined(x, y)?,

            B::Handle => return self.handle(x, y),
            B::Perform => return self.perform(x),
            B::Resume => return self.resume(x, y),
            B::Trace => {
                // The frames of a continuation that has not been resumed,
                // innermost first, as a list of strings.
                if !self.heap.is(x, CONT) {
                    return self.raise("not-a-continuation", x);
                }
                let frames = self.heap.get(x, 0);
                if frames == Word::UNBOUND {
                    return self.raise("dead-continuation", x);
                }
                let lines = self.trace_lines(Word::NIL, frames, Word::NIL);
                let items: Vec<Word> = lines.iter().map(|l| self.heap.alloc_str(l)).collect();
                self.list(PAIR, &items)
            }
        };
        self.ret(value);
        Ok(())
    }

    // -- argument checks ------------------------------------------------------

    fn is_num(&self, w: Word) -> bool {
        w.is_int() || self.heap.is(w, FLOAT)
    }

    pub(crate) fn num_of(&self, w: Word) -> Option<f64> {
        if w.is_int() {
            Some(w.as_int() as f64)
        } else if self.heap.is(w, FLOAT) {
            Some(self.heap.float(w))
        } else {
            None
        }
    }

    fn want_num(&mut self, w: Word) -> Step<f64> {
        match self.num_of(w) {
            Some(n) => Ok(n),
            None => self.raise("not-a-number", w),
        }
    }

    /// A whole, non-negative number.
    fn want_index(&mut self, w: Word) -> Step<usize> {
        if w.is_int() && w.as_int() >= 0 {
            Ok(w.as_int() as usize)
        } else {
            self.raise("not-an-index", w)
        }
    }

    fn want_str(&mut self, w: Word) -> Step<String> {
        if self.heap.is(w, STR) {
            Ok(self.heap.str(w).to_string())
        } else {
            self.raise("not-a-string", w)
        }
    }

    fn want_pair(&mut self, w: Word, field: usize) -> Step<Word> {
        if self.heap.is(w, PAIR) {
            Ok(self.heap.get(w, field))
        } else {
            self.raise("not-a-pair", w)
        }
    }

    fn want_list(&mut self, list: Word) -> Step<Vec<Word>> {
        let mut out = Vec::new();
        let mut p = list;
        while p != Word::NIL {
            if !self.heap.is(p, PAIR) {
                return self.raise("not-a-list", list);
            }
            out.push(self.heap.get(p, 0));
            p = self.heap.get(p, 1);
        }
        Ok(out)
    }

    // -- input and output ----------------------------------------------------

    fn done_value(&mut self, done: Done) -> Word {
        match done {
            Done::Unit => Word::TRUE,
            Done::Nothing => Word::NIL,
            Done::Text(text) => self.heap.alloc_str(&text),
            Done::Symbol(name) => Word::sym(self.intern(&name)),
            Done::Number(n) => self.number(n),
            Done::List(items) => {
                let items: Vec<Word> = items.into_iter().map(|d| self.done_value(d)).collect();
                self.list(PAIR, &items)
            }
        }
    }

    /// Read a request such as (sleep 100) or (slurp "path") into plain data
    /// that can be handed to another thread.
    /// (io/submit request), for an owner: a ticket, or (error payload) if
    /// the request makes no sense. It does not raise: the caller is a
    /// scheduler, and the mistake belongs to one of its processes.
    fn io_submit(&mut self, owner: u32, request: Word) -> Word {
        match self.io_request(request) {
            Some(request) => Word::int(self.io.submit_for(owner, request) as i32).unwrap(),
            None => {
                let kind = Word::sym(self.intern("bad-io-request"));
                let payload = self.list(PAIR, &[Word::sym(self.special.error), kind, request]);
                let tag = Word::sym(self.special.error);
                self.list(PAIR, &[tag, payload])
            }
        }
    }

    /// (io/poll ms), for an owner: waits at most ms, or with () for as long
    /// as anything of the owner's is pending. Gives (ticket result) or ().
    fn io_poll(&mut self, owner: u32, ms: Word) -> Step<Word> {
        let timeout = if ms == Word::NIL {
            None
        } else {
            Some(crate::io::duration_ms(self.want_num(ms)?))
        };
        let polled = self.io.poll(timeout, owner);
        if self.io.interrupted() {
            // woken to stop, not because something finished
            self.io.clear_interrupt();
            let trace = self.trace(Word::NIL, self.k, self.m);
            return Err(Fault::Fatal(format!("interrupted{}", trace.join(""))));
        }
        Ok(match polled {
            None => Word::NIL,
            // a timer's sleep: the scheduler it belongs to has
            // sent what it was set to send
            Some((ticket, _)) if self.fire_timer(ticket) => Word::TRUE,
            Some((ticket, outcome)) => {
                let result = match outcome {
                    Ok(done) => {
                        let value = self.done_value(done);
                        let ok = Word::sym(self.intern("ok"));
                        self.list(PAIR, &[ok, value])
                    }
                    Err(message) => {
                        let kind = Word::sym(self.intern("io"));
                        let message = self.heap.alloc_str(&message);
                        let payload = self.list(PAIR, &[Word::sym(self.special.error), kind, message]);
                        self.list(PAIR, &[Word::sym(self.special.error), payload])
                    }
                };
                self.list(PAIR, &[Word::int(ticket as i32).unwrap(), result])
            }
        })
    }

    fn io_request(&self, request: Word) -> Option<Request> {
        let mut items = Vec::new();
        let mut p = request;
        while self.heap.is(p, PAIR) {
            items.push(self.heap.get(p, 0));
            p = self.heap.get(p, 1);
        }
        let name = &self.symbols[items.first()?.as_imm(SUB_SYM)? as usize];
        let text = |w: &Word| self.heap.is(*w, STR).then(|| self.heap.str(*w).to_string());
        match (name.as_str(), &items[1..]) {
            ("sleep", [ms]) => {
                let ms = self.num_of(*ms)?;
                (ms >= 0.0).then(|| Request::Sleep(crate::io::duration_ms(ms)))
            }
            ("slurp", [path]) => Some(Request::Slurp(text(path)?)),
            ("spew", [path, data]) => {
                // a string, or a list written one item per line
                let data = text(data).or_else(|| {
                    let mut lines = Vec::new();
                    let mut p = *data;
                    while self.heap.is(p, PAIR) {
                        lines.push(self.display(self.heap.get(p, 0)));
                        p = self.heap.get(p, 1);
                    }
                    (p == Word::NIL).then(|| lines.join("\n"))
                })?;
                Some(Request::Spew(text(path)?, data))
            }
            ("read-line", []) => Some(Request::ReadLine),
            ("next", [stream]) => {
                let stream = &self.symbols[stream.as_imm(SUB_SYM)? as usize];
                self.io.stream_id(stream).map(Request::Next)
            }
            // one the host program added
            (name, arguments) => {
                let (_, read) = self.host_requests.iter().find(|(known, _)| known == name)?;
                read(self, arguments)
            }
        }
    }

    // -- dictionaries --------------------------------------------------------
    //
    // A persistent binary trie over the bits of the key word, low bit first.
    // The empty dictionary is (). A node is a DICT cell (value . kids), where
    // value is UNBOUND if no key ends here and kids is () or an EXT cell
    // (zero-branch . one-branch). An update copies the path to the key, at
    // most 32 nodes, and shares everything else with the old dictionary.

    /// Check the dictionary and key arguments; return the key's bits.
    fn want_key(&mut self, dict: Word, key: Word) -> Step<u32> {
        if dict != Word::NIL && !self.heap.is(dict, DICT) {
            return self.raise("not-a-dict", dict);
        }
        if key.is_cell() {
            return self.raise("not-a-key", key);
        }
        Ok(key.0)
    }

    fn dict_find(&self, mut node: Word, mut key: u32) -> Word {
        while node != Word::NIL {
            if key == 0 {
                return self.heap.get(node, 0);
            }
            let kids = self.heap.get(node, 1);
            if kids == Word::NIL {
                break;
            }
            node = self.heap.get(kids, (key & 1) as usize);
            key >>= 1;
        }
        Word::UNBOUND
    }

    fn dict_parts(&self, node: Word) -> (Word, Word, Word) {
        if node == Word::NIL {
            return (Word::UNBOUND, Word::NIL, Word::NIL);
        }
        let kids = self.heap.get(node, 1);
        if kids == Word::NIL {
            return (self.heap.get(node, 0), Word::NIL, Word::NIL);
        }
        (self.heap.get(node, 0), self.heap.get(kids, 0), self.heap.get(kids, 1))
    }

    fn dict_node(&mut self, value: Word, zero: Word, one: Word) -> Word {
        if zero == Word::NIL && one == Word::NIL {
            if value == Word::UNBOUND {
                return Word::NIL; // nothing left below here
            }
            return self.heap.alloc(DICT, value, Word::NIL);
        }
        let kids = self.heap.alloc(EXT, zero, one);
        self.heap.alloc(DICT, value, kids)
    }

    fn dict_put(&mut self, node: Word, key: u32, value: Word) -> Word {
        let (here, zero, one) = self.dict_parts(node);
        if key == 0 {
            self.dict_node(value, zero, one)
        } else if key & 1 == 0 {
            let zero = self.dict_put(zero, key >> 1, value);
            self.dict_node(here, zero, one)
        } else {
            let one = self.dict_put(one, key >> 1, value);
            self.dict_node(here, zero, one)
        }
    }

    fn dict_del(&mut self, node: Word, key: u32) -> Word {
        if self.dict_find(node, key) == Word::UNBOUND {
            return node; // absent: share the whole thing
        }
        let (here, zero, one) = self.dict_parts(node);
        if key == 0 {
            self.dict_node(Word::UNBOUND, zero, one)
        } else if key & 1 == 0 {
            let zero = self.dict_del(zero, key >> 1);
            self.dict_node(here, zero, one)
        } else {
            let one = self.dict_del(one, key >> 1);
            self.dict_node(here, zero, one)
        }
    }

    fn dict_keys(&self, node: Word, bits: u32, depth: u32, out: &mut Vec<Word>) {
        if node == Word::NIL {
            return;
        }
        let (here, zero, one) = self.dict_parts(node);
        if here != Word::UNBOUND {
            out.push(Word(bits));
        }
        if depth < 32 {
            self.dict_keys(zero, bits, depth + 1, out);
            self.dict_keys(one, bits | 1 << depth, depth + 1, out);
        }
    }

    // -- comparison -----------------------------------------------------------

    /// Order two numbers, two strings or two booleans. The outer `None`
    /// means the pair cannot be compared; the inner one is NaN.
    fn compare(&self, a: Word, b: Word) -> Option<Option<Ordering>> {
        if let (Some(m), Some(n)) = (self.num_of(a), self.num_of(b)) {
            return Some(m.partial_cmp(&n));
        }
        if self.heap.is(a, STR) && self.heap.is(b, STR) {
            return Some(Some(self.heap.str(a).cmp(self.heap.str(b))));
        }
        let boolean = |w: Word| (w == Word::TRUE || w == Word::FALSE).then_some(w == Word::TRUE);
        match (boolean(a), boolean(b)) {
            (Some(p), Some(q)) => Some(Some(p.cmp(&q))),
            _ => None,
        }
    }

    /// Structural equality: pairs by content, strings and numbers by value,
    /// everything else by identity.
    /// Lists are compared item by item along their length, in a loop. An
    /// item that is itself a list is put aside and compared afterwards, so
    /// that lists nested a million deep are compared without a million
    /// calls on the stack of the machine this runs on. A flat list puts
    /// nothing aside, and the first few put aside need no allocation.
    pub fn equal(&self, a: Word, b: Word) -> bool {
        // most comparisons are of two things that are not both lists
        if a == b {
            return true;
        }
        if !a.is_cell() || !b.is_cell() {
            return false;
        }
        match self.lists_in(a, b) {
            Some((a, b)) => self.equal_lists(a, b),
            None => self.same(a, b),
        }
    }

    /// If two values are compared by comparing two lists, the lists: two
    /// pairs are themselves, and two records of the same class are their
    /// values.
    fn lists_in(&self, a: Word, b: Word) -> Option<(Word, Word)> {
        if !a.is_cell() || !b.is_cell() {
            return None;
        }
        match (self.heap.kind(a), self.heap.kind(b)) {
            (PAIR, PAIR) => Some((a, b)),
            (RECORD, RECORD) if self.heap.get(a, 0) == self.heap.get(b, 0) => {
                Some((self.heap.get(a, 1), self.heap.get(b, 1)))
            }
            _ => None,
        }
    }

    fn equal_lists(&self, mut a: Word, mut b: Word) -> bool {
        let mut near = [(Word::NIL, Word::NIL); 8];
        let mut held = 0;
        let mut far: Vec<(Word, Word)> = Vec::new();
        loop {
            if a != b {
                if self.heap.is(a, PAIR) && self.heap.is(b, PAIR) {
                    let (first_a, first_b) = (self.heap.get(a, 0), self.heap.get(b, 0));
                    if first_a != first_b {
                        match self.lists_in(first_a, first_b) {
                            Some(lists) if held < near.len() => {
                                near[held] = lists;
                                held += 1;
                            }
                            Some(lists) => far.push(lists),
                            None if self.same(first_a, first_b) => {}
                            None => return false,
                        }
                    }
                    a = self.heap.get(a, 1);
                    b = self.heap.get(b, 1);
                    continue;
                }
                // the ends of two lists that do not end in ()
                match self.lists_in(a, b) {
                    Some(lists) => {
                        (a, b) = lists;
                        continue;
                    }
                    None if self.same(a, b) => {}
                    None => return false,
                }
            }
            // in any order: all of them must be equal
            if let Some(pair) = far.pop() {
                (a, b) = pair;
            } else if held > 0 {
                held -= 1;
                (a, b) = near[held];
            } else {
                return true;
            }
        }
    }

    /// Whether two values that are not both lists, or both records of one
    /// class, are equal.
    fn same(&self, a: Word, b: Word) -> bool {
        if a == b {
            return true;
        }
        if !a.is_cell() || !b.is_cell() {
            return false;
        }
        match (self.heap.kind(a), self.heap.kind(b)) {
            (STR, STR) => self.heap.str(a) == self.heap.str(b),
            (FLOAT, FLOAT) => self.heap.float(a) == self.heap.float(b),
            // The same code over the same environment is the same
            // function, in whichever cell: a local function is made
            // anew each time one defined beside it names it.
            (CLOSURE, CLOSURE) => {
                self.heap.get(a, 0) == self.heap.get(b, 0) && self.heap.get(a, 1) == self.heap.get(b, 1)
            }
            _ => false,
        }
    }
}

/// Pad to `width` characters by repeating `fill`, as JavaScript's
/// padStart and padEnd do.
fn pad(s: &str, width: usize, fill: &str, at_start: bool) -> String {
    let have = s.chars().count();
    if have >= width || fill.is_empty() {
        return s.to_string();
    }
    let padding: String = fill.chars().cycle().take(width - have).collect();
    if at_start {
        padding + s
    } else {
        s.to_string() + &padding
    }
}
