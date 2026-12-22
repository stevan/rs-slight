# Sublime Text: Slight

`Slight/` is a Sublime Text package with a syntax for `.slight` files.
What it tells apart:

- **Definitions**, by what they define: the function a `defun`,
  `defgeneric` or `defmethod` names (for Goto Symbol) and its parameters,
  a rest parameter's `...`, and in a method the class beside each
  parameter; the class a `defrecord` names, its parent and its slots; the
  name a `define` or an `alias` gives. The private forms (`defun-`,
  `define-`, `defrecord-`, `defgeneric-`) are the same.
- **Special forms**, by kind: conditionals (`if when cond case match and
  or do`), `recv`, `fork`, `let`, `quote`, `lambda`, and `next-method`.
- **Calls that stop here and go somewhere else**, apart from other calls:
  everything in `proc/`, `io/` and `ctl/`, and `handle perform resume
  apply try raise print pprint`.
- **In a pattern**: `_`, `...rest`, and the `^` of `^name`.
- **Atoms**: `:symbols` and quoted symbols; numbers as the reader takes
  them (`-7` and `1.5` are numbers, `1e3` is a name); strings and their
  escapes; `#t #f #true #false`; `@ARGV` and `sys/argv`.
- **A backslash that does nothing**: the reader takes `\q` to be `q`. It
  is legal, and marked as deprecated because it is probably a mistake.

`Ctrl+/` (`Cmd+/`) comments lines out with `;`.

To install, link the folder into Sublime's Packages folder (Preferences
> Browse Packages... shows where it is):

    # macOS
    ln -s "$PWD/editors/sublime/Slight" ~/Library/Application\ Support/Sublime\ Text/Packages/Slight
    # Linux
    ln -s "$PWD/editors/sublime/Slight" ~/.config/sublime-text/Packages/Slight

Being a link, it follows the repository.

`syntax_test_slight.slight` is Sublime's own kind of test: open it and
build (`Ctrl+B`, "Syntax Tests"). Each assertion line, `; ^^^ scope`,
says what the columns it points at must be in the line above it. When
the language gains a special form, or a function worth showing apart,
the syntax and its test should too: the reader is `src/reader.rs`, and
the forms the resolver knows are `Special` in `src/machine.rs`.

Without Sublime, [syntect](https://github.com/trishume/syntect) reads the
same syntaxes and runs the same tests. It looks for the package in a
folder called `Packages`:

    git clone https://github.com/trishume/syntect && cd syntect
    mkdir -p /tmp/Packages
    ln -s /path/to/rs-slight/editors/sublime/Slight /tmp/Packages/Slight
    cargo run --release --example syntest -- \
        /tmp/Packages/Slight/syntax_test_slight.slight /tmp/Packages

That is how the test was run when this was written, and not in Sublime
itself. It is not part of `cargo test`: the language has no dependencies
and this would be one.

## Where this came from

It is the package from [a64-slight](https://github.com/stevan/a64-slight/tree/main/editors/sublime),
changed to fit this language. What went:

- the second syntax, Sly, for `.sly` files: there is no C-style syntax
  here;
- `=doc` blocks, `@include`, the type forms (`deftype`, `sig`, `the`),
  `#(` tuples, `$$`, `^$$` and `%ENV`: none of them is in this language;
- a backquote and a comma as errors: here they are ordinary characters
  in a name;
- `1.5e3` as a number, and `\u{...}` as an escape: the reader here takes
  neither.

What came: `define`, `alias` and the private forms; the record and
generic function forms; named lambdas; `...rest`, `^name` and `_`; the
short `#t` and `#f`; and functions shown apart by their namespace, since
here the process functions are all in `proc/`.
