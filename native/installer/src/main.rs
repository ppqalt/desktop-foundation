use foundation_installer::{
    CommandSpec, Mode, Request, checked,
    engine::{Engine, source_policy},
    inspect::inspect_for,
    plan::build_plan,
    runner::SystemRunner,
};
use std::{collections::BTreeSet, env, path::PathBuf};

struct Options {
    command: String,
    root: PathBuf,
    source: Option<PathBuf>,
    state: Option<PathBuf>,
    inventory: Option<PathBuf>,
    update: Option<String>,
    request: Request,
    dry: bool,
    json: bool,
    yes: bool,
}
fn parse(args: impl IntoIterator<Item = String>) -> Result<Options, String> {
    let mut o = Options {
        command: "install".into(),
        root: env::current_dir().map_err(|e| e.to_string())?,
        source: None,
        state: None,
        inventory: None,
        update: None,
        request: Request::default(),
        dry: false,
        json: false,
        yes: false,
    };
    let mut args = args.into_iter();
    let mut seen = BTreeSet::new();
    let mut command_seen = false;
    while let Some(arg) = args.next() {
        match arg.as_str(){
            "--help"|"-h"=>return Err("help".into()),
            "inspect"|"plan"|"install"|"update"|"repair"|"resume"|"rollback"|"check"|"status"|"module"=>{if command_seen{return Err("Only one installer command is allowed".into());}o.command=arg;command_seen=true;if o.command=="module"{o.request.module=Some(args.next().ok_or("module requires a name")?);}},
            "--root"|"--source-root"|"--state"|"--inventory"|"--update-ref"|"--mode"|"--profile"|"--hardware-profile"|"--approve"=>{
                if arg!="--approve"&&!seen.insert(arg.clone()){return Err(format!("Duplicate option {arg}"));}
                let value=args.next().ok_or_else(||format!("{arg} requires a value"))?;
                match arg.as_str(){"--root"=>o.root=value.into(),"--source-root"=>o.source=Some(value.into()),"--state"=>o.state=Some(value.into()),"--inventory"=>o.inventory=Some(value.into()),"--update-ref"=>o.update=Some(value),"--mode"=>o.request.mode=match value.as_str(){"standard"=>Mode::Standard,"all"=>Mode::All,_=>return Err("Mode must be standard or all".into())},"--approve"=>{o.request.approvals.insert(value);},_=>{if seen.contains("--profile")&&seen.contains("--hardware-profile"){return Err("Duplicate profile selection".into());}o.request.profile=value;}}
            },
            "--dry-run"=>o.dry=true,"--json"=>o.json=true,"--yes"=>o.yes=true,"--no-packages"=>o.request.no_packages=true,"--packages-only"=>o.request.packages_only=true,
            "--greeter"=>o.request.greeter=true,"--no-greeter"=>o.request.greeter=false,"--core"=>o.request.mode=Mode::Standard,"--personal"=>o.request.mode=Mode::All,"--check"=>o.command="check".into(),
            "--clean-boot"=>return Err("Boot cleanup requires separately reviewed boot helpers; the installer does not modify Limine or GRUB".into()),
            _=>return Err(format!("Unknown option {arg}")),
        }
    }
    if o.request.profile.is_empty()
        || !o
            .request
            .profile
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err("Invalid profile name".into());
    }
    Ok(o)
}
fn print_help() {
    println!(
        "foundation-installer [--root CHECKOUT] inspect|plan|install|update|repair|resume|rollback|check|status|module NAME\n\n--mode standard|all  --profile NAME  --dry-run  --json\n--no-packages  --packages-only  --no-greeter  --greeter\n--approve ID  --yes (ordinary install confirmation only)\n\nModules: spicetify, geode, odysseus, paru.\nUpdate/repair rebuild and reconcile the checked-out source. Remote bootstrap passes an exact --update-ref with verified --source-root.\nPlan, inspect and check never provision packages or change desktop settings."
    );
}
fn execute(mut o: Options) -> Result<(), String> {
    if unsafe { libc::geteuid() } == 0
        && !o.dry
        && !matches!(o.command.as_str(), "inspect" | "plan" | "check" | "status")
    {
        return Err("Run installation and recovery as the normal desktop user; only approved system steps request sudo".into());
    }
    if o.json && !o.dry && !matches!(o.command.as_str(), "inspect" | "plan" | "status") {
        return Err("--json is supported for inspect, plan, status and dry-run. Applying operations use human-readable progress and durable JSON journals".into());
    }
    let root = o
        .root
        .canonicalize()
        .map_err(|e| format!("Checkout {}: {e}", o.root.display()))?;
    let mut source = o
        .source
        .unwrap_or_else(|| root.clone())
        .canonicalize()
        .map_err(|e| format!("Candidate source: {e}"))?;
    if !source.join("config/application-roles.json").is_file() {
        return Err("Source is not a Desktop Foundation checkout".into());
    }
    if source != root
        && o.update.is_none()
        && !o.dry
        && !matches!(o.command.as_str(), "inspect" | "plan" | "check" | "status")
    {
        return Err("A separate --source-root is read-only unless paired with an exact --update-ref. Apply reviewed source through the owning checkout to avoid mixing adapter versions".into());
    }
    let mut runner = SystemRunner::default();
    let facts = if matches!(o.command.as_str(), "status" | "resume" | "rollback")
        && (o.dry || o.command == "status")
    {
        if o.inventory.is_some() {
            return Err("Fixture inventory cannot control recovery".into());
        }
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or("HOME unavailable")?;
        foundation_installer::inspect::HostFacts {
            state_home: env::var_os("XDG_STATE_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".local/state")),
            home,
            ..Default::default()
        }
    } else if let Some(path) = &o.inventory {
        if !(o.command == "inspect" || o.command == "plan" || o.dry)
            && !matches!(
                o.command.as_str(),
                "check" | "resume" | "rollback" | "status"
            )
        {
            return Err(
                "Fixture inventory may only be used for read-only inspect/plan/dry-run".into(),
            );
        }
        if matches!(
            o.command.as_str(),
            "check" | "resume" | "rollback" | "status"
        ) {
            return Err("Fixture inventory cannot control check or recovery".into());
        }
        foundation_installer::journal::read_owned_json(path)?
    } else {
        inspect_for(&root, &source, &mut runner)?
    };
    let state = o
        .state
        .unwrap_or_else(|| facts.state_home.join("desktop-foundation/installer"));
    if o.command == "inspect" {
        println!(
            "{}",
            serde_json::to_string_pretty(&facts).map_err(|e| e.to_string())?
        );
        return Ok(());
    }
    if o.command == "check" {
        let mut doctor = CommandSpec::new(
            root.join("scripts/doctor").to_string_lossy(),
            ["--standard"],
        );
        if !facts.executables.contains_key("niri") {
            doctor.args.push("--installation".into());
        }
        if facts.dm.selected.as_deref() != Some("greetd") {
            doctor.args.push("--no-greeter".into());
        }
        let out = checked(&mut runner, &doctor)?;
        print!("{}", out.stdout);
        let binary = root.join("scripts/foundation");
        checked(
            &mut runner,
            &CommandSpec::new(
                binary.to_string_lossy(),
                ["app-roles", "check", "--personal"],
            ),
        )?;
        println!("Desktop Foundation checks passed (runtime/hardware acceptance remains separate)");
        return Ok(());
    }
    if matches!(o.command.as_str(), "resume" | "rollback" | "status") {
        let mut engine = Engine {
            root,
            source,
            state,
            facts,
            runner: &mut runner,
        };
        let tx = if o.dry {
            engine.status()?
        } else {
            match o.command.as_str() {
                "resume" => engine.resume()?,
                "rollback" => engine.rollback()?,
                _ => engine.status()?,
            }
        };
        println!(
            "{}",
            serde_json::to_string_pretty(&tx).map_err(|e| e.to_string())?
        );
        return Ok(());
    }
    let update = source_policy(&mut runner, &root, &source, o.update.as_deref())?;
    if update.as_ref().is_some_and(|u| !u.changed) {
        source = root.clone();
    }
    let plan = build_plan(&source, &facts, &o.request)?;
    if o.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&plan).map_err(|e| e.to_string())?
        );
    } else {
        println!(
            "Desktop Foundation {:?}; profile {}; file manager {}; keyring {}",
            o.request.mode, plan.profile, plan.file_manager.desktop, plan.keyring
        );
        println!(
            "Repository packages: {}\nAUR packages: {}\nModules: {}",
            plan.packages.join(", "),
            plan.aur_packages.join(", "),
            plan.modules.join(", ")
        );
        for step in &plan.steps {
            println!(
                "  {}: {}{}",
                step.id,
                step.label,
                step.approval
                    .as_ref()
                    .map(|a| format!(" [approval: {a}]"))
                    .unwrap_or_default()
            );
        }
        for warning in &plan.warnings {
            println!("Notice: {warning}");
        }
        for (module, reason) in &plan.skipped_modules {
            println!("Skipped {module}: {reason}");
        }
        for conflict in &plan.conflicts {
            eprintln!("Blocked: {conflict}");
        }
        if let Some(u) = &update {
            println!(
                "Source: {} -> {} ({})",
                u.old_head,
                u.target,
                if u.changed {
                    "guarded fast-forward"
                } else {
                    "existing local work retained"
                }
            );
        }
    }
    if o.dry || o.command == "plan" {
        return if plan.valid {
            Ok(())
        } else {
            Err("Plan has unresolved conflicts; no changes made".into())
        };
    }
    if unsafe { libc::geteuid() } == 0 {
        return Err("Run installer as the normal desktop user. It requests sudo for approved package/system steps only".into());
    }
    if !plan.valid {
        return Err(format!(
            "Resolve installation conflicts before applying: {}",
            plan.conflicts.join("; ")
        ));
    }
    for approval in plan
        .required_approvals
        .difference(&o.request.approvals)
        .cloned()
        .collect::<Vec<_>>()
    {
        use std::io::{IsTerminal, Write};
        if !std::io::stdin().is_terminal() {
            return Err(format!(
                "Explicit approval required: --approve {approval}; --yes only confirms ordinary installation"
            ));
        }
        let reason = match approval.as_str() {
            "aur" => "execute reviewed community package build recipes as your login user",
            "display-manager" => "configure greetd/PAM for the next login on this machine",
            "keyring" => "change the Secret Service credential provider",
            _ => "apply the named sensitive operation shown in the plan",
        };
        print!("Approve {approval}: {reason}? [y/N] ");
        std::io::stdout().flush().map_err(|e| e.to_string())?;
        let mut answer = String::new();
        std::io::stdin()
            .read_line(&mut answer)
            .map_err(|e| e.to_string())?;
        if !matches!(answer.trim(), "y" | "Y" | "yes") {
            return Err(format!(
                "Stopped before {approval}; no installation phases were applied"
            ));
        }
        o.request.approvals.insert(approval);
    }
    if !o.yes {
        use std::io::{IsTerminal, Write};
        if !std::io::stdin().is_terminal() {
            return Err("Review --dry-run first; unattended application requires --yes and explicit --approve IDs".into());
        }
        print!("Apply this installation plan? [y/N] ");
        std::io::stdout().flush().map_err(|e| e.to_string())?;
        let mut answer = String::new();
        std::io::stdin()
            .read_line(&mut answer)
            .map_err(|e| e.to_string())?;
        if !matches!(answer.trim(), "y" | "Y" | "yes") {
            return Err("Stopped before creating an installation journal".into());
        }
    }
    let mut engine = Engine {
        root,
        source,
        state,
        facts,
        runner: &mut runner,
    };
    let tx = engine.install(plan, o.request, update)?;
    println!(
        "Installation complete. Journal {}. Package changes are retained. Encrypted keyrings, browser profiles and personal application data are not touched.",
        tx.id
    );
    Ok(())
}
fn main() {
    match parse(env::args().skip(1)) {
        Ok(o) => {
            if let Err(e) = execute(o) {
                eprintln!("foundation-installer: {e}");
                std::process::exit(1);
            }
        }
        Err(e) if e == "help" => print_help(),
        Err(e) => {
            eprintln!("foundation-installer: {e}");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_duplicate_ownership_options() {
        assert!(parse(["--root", "a", "--root", "b"].map(String::from)).is_err());
        assert!(parse(["--source-root", "a", "--source-root", "b"].map(String::from)).is_err());
    }
    #[test]
    fn defaults_standard_and_explicit_all() {
        assert_eq!(parse(Vec::new()).unwrap().request.mode, Mode::Standard);
        assert_eq!(
            parse(["--mode", "all"].map(String::from))
                .unwrap()
                .request
                .mode,
            Mode::All
        );
    }
    #[test]
    fn no_implicit_security_approval() {
        assert!(
            parse(["--yes"].map(String::from))
                .unwrap()
                .request
                .approvals
                .is_empty()
        );
        assert!(parse(["--clean-boot"].map(String::from)).is_err());
    }
}
