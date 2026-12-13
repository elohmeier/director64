//! Compare freshly measured synthetic original-engine observations with our
//! ink implementation (ports `tools/reference/compare-ink.c`).
//! Inputs/expected values come from the original, never from us.

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    use std::io::Read;
    use std::process::ExitCode;

    use director64_runtime::director::imaging::{dg_ink_lighten_channel, dg_ink_tint_channel};

    let mut input = String::new();
    if std::io::stdin().read_to_string(&mut input).is_err() {
        return ExitCode::from(1);
    }

    let mut tokens = input.split_whitespace();
    let mut rows: u32 = 0;
    let mut errors: u32 = 0;
    while let (
        Some(Ok(ink)),
        Some(Ok(s)),
        Some(Ok(f)),
        Some(Ok(b)),
        Some(Ok(r)),
        Some(Ok(g)),
        Some(Ok(blue)),
    ) = (
        tokens.next().map(str::parse::<u32>),
        tokens.next().map(str::parse::<u32>),
        tokens.next().map(str::parse::<u32>),
        tokens.next().map(str::parse::<u32>),
        tokens.next().map(str::parse::<u32>),
        tokens.next().map(str::parse::<u32>),
        tokens.next().map(str::parse::<u32>),
    ) {
        let actual = if ink == 40 {
            dg_ink_lighten_channel(s, f, b)
        } else {
            dg_ink_tint_channel(s, f, b)
        };
        if actual != r || actual != g || actual != blue {
            eprintln!("ink{ink} src{s} fore{f} back{b}: port{actual} original({r},{g},{blue})");
            errors += 1;
        }
        rows += 1;
    }

    println!("{rows} original observations, {errors} mismatches");
    if errors != 0 || rows != 448 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}
