//! Reading the options of subcommands (`--force`, `--count N`…): pure functions, testable without network or terminal.

use std::str::FromStr;

/// True if one of the options `names` is among the arguments: `has_flag(&args, &["--debug"])`.
pub(crate) fn has_flag(args: &[String], names: &[&str]) -> bool {
    args.iter().any(|a| names.contains(&a.as_str()))
}

/// Value following the first of the options `names` found (`--count 20`), read as a number. `None` if the option is missing, has no
/// value or if the value is not valid: the caller then applies its default.
pub(crate) fn flag_number<T: FromStr>(args: &[String], names: &[&str]) -> Option<T> {
    let i = args.iter().position(|a| names.contains(&a.as_str()))?;
    args.get(i + 1)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn flag_present_or_absent() {
        let a = args(&["login", "--force"]);
        assert!(has_flag(&a, &["--force"]));
        assert!(has_flag(&a, &["--debug", "--force"]));
        assert!(!has_flag(&a, &["--debug"]));
        assert!(!has_flag(&[], &["--force"]));
    }

    #[test]
    fn number_after_the_option() {
        let a = args(&["account", "--debug", "--count", "20"]);
        assert_eq!(flag_number::<u32>(&a, &["--count"]), Some(20));
        // Several possible names: the first one found wins.
        let b = args(&["offline", "--count", "7", "--max", "9"]);
        assert_eq!(flag_number::<usize>(&b, &["--max", "--count"]), Some(7));
        assert_eq!(flag_number::<usize>(&b, &["--max"]), Some(9));
    }

    #[test]
    fn number_missing_or_invalid() {
        assert_eq!(flag_number::<u32>(&args(&["account"]), &["--count"]), None);
        // Option in last position: no value.
        assert_eq!(flag_number::<u32>(&args(&["account", "--count"]), &["--count"]), None);
        assert_eq!(flag_number::<u32>(&args(&["account", "--count", "beaucoup"]), &["--count"]), None);
        assert_eq!(flag_number::<u32>(&args(&["account", "--count", "-3"]), &["--count"]), None);
    }
}
