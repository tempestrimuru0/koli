# env

Arguments, environment variables and exit (Rust's `std::env` and `std::process::exit`).

```
args() -> [str]                 the arguments, without the program name
env_var(name: str) -> str?      none if the variable is not set
exit(code: i64)                 ends the program now
```

With `koli run`, the arguments of the program go after `--`: `koli run tool.koli -- a b`.

`exit` does not come back, but the compiler does not know it: in a function with a return type, still end with `return`.

## Example

```koli
use env

fn main() {
    print(len(env.args()), " arguments")
    print(env.env_var("KOLI_EXAMPLE_UNSET") else "not set")
    env.exit(0)
    print("never printed")
}
```

```output
0 arguments
not set
```
