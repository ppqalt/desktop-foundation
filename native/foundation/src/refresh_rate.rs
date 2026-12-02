//! Select advertised Niri modes without changing resolution or enabling outputs.
use crate::{Result, invalid, process};
use serde::Deserialize;
use std::{collections::BTreeMap, time::Duration};

#[derive(Deserialize)]
struct Output {
    current_mode: Option<usize>,
    modes: Vec<Mode>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
struct Mode {
    width: u32,
    height: u32,
    refresh_rate: u32,
}

impl Mode {
    fn argument(self) -> String {
        format!(
            "{}x{}@{}.{:03}",
            self.width,
            self.height,
            self.refresh_rate / 1000,
            self.refresh_rate % 1000
        )
    }
}

fn fastest(output: &Output) -> Result<Option<(Mode, Mode)>> {
    let Some(index) = output.current_mode else {
        return Ok(None);
    };
    let current = *output
        .modes
        .get(index)
        .ok_or_else(|| invalid("Niri returned an invalid current mode"))?;
    let best = output
        .modes
        .iter()
        .copied()
        .filter(|mode| (mode.width, mode.height) == (current.width, current.height))
        .max_by_key(|mode| mode.refresh_rate)
        .expect("current mode is a candidate");
    Ok(Some((current, best)))
}

fn outputs() -> Result<BTreeMap<String, Output>> {
    let args = ["niri", "msg", "--json", "outputs"].map(str::to_owned);
    let response = process::checked(&args, None, Duration::from_secs(5), true)?;
    Ok(serde_json::from_slice(&response.stdout)?)
}

pub fn run(args: &[String]) -> Result<()> {
    let apply = match args {
        [] => false,
        [flag] if flag == "--apply" => true,
        _ => return Err(invalid("Usage: foundation refresh-rate [--apply]")),
    };
    let plan = outputs()?
        .into_iter()
        .map(|(name, output)| Ok((name, fastest(&output)?)))
        .collect::<Result<Vec<_>>>()?;
    let mut failures = Vec::new();
    for (name, modes) in plan {
        let Some((current, best)) = modes else {
            println!("{name}: disabled");
            continue;
        };
        if current == best {
            println!("{name}: already at {}", best.argument());
            continue;
        }
        println!("{name}: {} → {}", current.argument(), best.argument());
        if apply {
            let args =
                ["niri", "msg", "output", &name, "mode", &best.argument()].map(str::to_owned);
            let result =
                process::checked(&args, None, Duration::from_secs(5), true).and_then(|_| {
                    let updated = outputs()?;
                    let actual = updated
                        .get(&name)
                        .and_then(|output| output.modes.get(output.current_mode?));
                    if actual == Some(&best) {
                        Ok(())
                    } else {
                        Err(invalid("mode did not read back"))
                    }
                });
            if let Err(error) = result {
                failures.push(format!("{name}: {error}"));
            }
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(invalid(failures.join("\n")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_resolution_and_preserves_fractional_rates() {
        let output: Output = serde_json::from_str(
            r#"{"current_mode":0,"modes":[
          {"width":2560,"height":1440,"refresh_rate":59951},
          {"width":1920,"height":1080,"refresh_rate":240000},
          {"width":2560,"height":1440,"refresh_rate":143912}
        ]}"#,
        )
        .unwrap();
        assert_eq!(
            fastest(&output).unwrap().unwrap().1.argument(),
            "2560x1440@143.912"
        );
        assert!(
            fastest(&Output {
                current_mode: None,
                modes: output.modes
            })
            .unwrap()
            .is_none()
        );
    }
}
