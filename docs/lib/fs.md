# fs

Files and directories (Rust's `std::fs`), plus the text part of `std::path`.

```
read_file(path: str) -> str!              the whole file, byte for byte
write_file(path: str, data: str) -> !     creates or replaces
append_file(path: str, data: str) -> !    adds at the end, creates if missing
exists(path: str) -> bool                 file or directory
remove_file(path: str) -> !               files only
make_dir(path: str) -> !                  with every missing parent
list_dir(path: str) -> [str]!             names (not paths), sorted
join_path(a: str, b: str) -> str
file_name(path: str) -> str
extension(path: str) -> str?
```

Relative paths start from the current directory. The `!` functions fail with `cannot read PATH: ...` and similar; the text after the colon comes from the operating system.

The three path functions only work on text. Both `/` and `\` separate components, and a leading `C:` is a drive.

- `join_path` adds `/` when needed. An absolute `b` (starting with a separator or a drive) replaces `a`; an empty `a` or `b` gives the other one.
- `file_name` ignores trailing separators and `.` components. It is `""` for an empty path, a root, a drive, `.` or a path ending in `..`.
- `extension` is the text after the last dot of the file name. It is none without a dot and for names like `.profile`; `end.` has the extension `""`.

## Example

It creates `notes.txt` in the current directory and removes it.

```koli
use fs

fn main() {
    let path = fs.join_path(".", "notes.txt")
    try fs.write_file(path, "first\n")
    try fs.append_file(path, "second\n")
    print(try fs.read_file(path))
    print(fs.file_name(path), " ", fs.extension(path) else "-")
    try fs.remove_file(path)
    print(fs.exists(path))
}
```

```output
first
second

notes.txt txt
false
```
