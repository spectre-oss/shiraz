// SPDX-License-Identifier: GPL-3.0-only
//! Compare the generated reference with the parser without running commands.

use clap::{Command, CommandFactory, ValueEnum};
use shiraz_cli::commands::{Cli, daemon::CtlAction};
use shiraz_cli::multicall::{Argv0Action, dispatch_argv0};
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};

const CATALOG: &str = include_str!("../../../cmd.txt");

fn take(rows: &mut Vec<&'static str>, path: &str) -> &'static str {
    let index = rows
        .iter()
        .position(|row| {
            row.strip_prefix(path)
                .is_some_and(|tail| tail.is_empty() || tail.starts_with(' '))
        })
        .unwrap_or_else(|| panic!("missing {path} in cmd.txt"));
    rows.swap_remove(index)
}

fn check_tree(cmd: &Command, path: &str, rows: &mut Vec<&'static str>) {
    if cmd.has_subcommands() {
        take(rows, &format!("{path} help"));
        for sub in cmd.get_subcommands() {
            check_tree(sub, &format!("{path} {}", sub.get_name()), rows);
        }
        return;
    }
    // ctl uses a ValueEnum rather than nested subcommands.
    if path == "shiraz ctl" {
        for action in CtlAction::value_variants() {
            let name = action.to_possible_value().unwrap();
            let line = take(rows, &format!("{path} {}", name.get_name()));
            assert_eq!(
                line.ends_with(" <package>"),
                *action == CtlAction::Stop,
                "{line}"
            );
        }
        return;
    }

    let line = take(rows, path);
    if path == "shiraz daemon" {
        // dispatch_argv0 forwards this entire argument list to shiraz-daemon.
        return;
    }
    let declared: BTreeSet<_> = line
        .split([' ', '[', ']', '(', ')', '|'])
        .filter_map(|word| word.strip_prefix("--"))
        .collect();
    let actual: BTreeSet<_> = cmd
        .get_arguments()
        .filter_map(|arg| arg.get_long())
        .collect();
    assert_eq!(declared, actual, "options for {path}");
    for arg in cmd.get_arguments() {
        if let Some(flag) = arg.get_long() {
            let prefix = format!("--{flag} <");
            assert_eq!(
                line.contains(&prefix),
                arg.get_action().takes_values(),
                "{path} --{flag}"
            );
            if arg.is_required_set() {
                let required = line.split('[').next().unwrap();
                assert!(required.contains(&prefix), "{path} requires --{flag}");
            }
        } else if arg.is_required_set() {
            let value = match arg.get_id().as_str() {
                "packages" => "package...",
                id => id,
            };
            assert!(
                line.contains(&format!("<{value}>")),
                "{path} requires {value}"
            );
        }
    }
}

#[test]
fn commands_and_flags_include_hidden_entries() {
    let root = Cli::command();
    assert_eq!(CATALOG.lines().next(), Some(root.get_name()));
    let mut rows: Vec<_> = CATALOG
        .lines()
        .filter(|line| line.starts_with("shiraz "))
        .collect();
    take(&mut rows, "shiraz --version");
    check_tree(&root, root.get_name(), &mut rows);
    assert!(
        rows.is_empty(),
        "unexpected or duplicate commands: {rows:?}"
    );
}

#[test]
fn executable_shortcuts_match_multicall_dispatch() {
    let mut expected: Vec<_> = CATALOG
        .lines()
        .filter(|line| {
            matches!(
                line.strip_prefix("shiraz ")
                    .and_then(|s| s.split_whitespace().next()),
                Some(
                    "ctl" | "resources" | "stop-resource" | "launch-app" | "install-app" | "daemon"
                )
            )
        })
        .collect();
    for row in CATALOG.lines().filter(|line| line.starts_with("shiraz-")) {
        let mut words = row.split_whitespace();
        let executable = OsStr::new(words.next().unwrap());
        let args: Vec<OsString> = words.map(Into::into).collect();
        let (prefix, rest) = match dispatch_argv0(executable, &args) {
            Argv0Action::ExecDaemon(args) => ("shiraz daemon", args),
            Argv0Action::CliArgs(args) => ("shiraz", args),
        };
        let expanded = format!("{prefix} {}", rest.join(OsStr::new(" ")).to_string_lossy());
        assert_eq!(take(&mut expected, &expanded), expanded);
    }
    assert!(expected.is_empty(), "missing shortcuts for {expected:?}");
}
