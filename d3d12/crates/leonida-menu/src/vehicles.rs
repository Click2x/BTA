//! BTA (20 Dec 2026): the vehicles the Spawn page offers, read once from a local list: `LEONIDA_VEHICLES`, else
//! `%LOCALAPPDATA%\BananaTheftAuto\vehicles.txt`. One vehicle a line, `model` or `model,Shown name`; `#` starts
//! a comment. The list is the player's own (names of their copy's models): nothing of it is in the repository.

use std::sync::OnceLock;

/// One vehicle: the model name the title knows it by, and the name the menu shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Vehicle {
    pub model: &'static str,
    pub shown: &'static str,
}

/// The vehicles of a list's text, in its order.
pub fn parse(text: &str) -> Vec<Vehicle> {
    text.lines()
        .map(|line| line.split('#').next().unwrap_or("").trim())
        .filter(|line| !line.is_empty())
        .filter_map(|line| {
            let (model, shown) = match line.split_once(',') {
                Some((m, s)) => (m.trim(), s.trim()),
                None => (line, line),
            };
            let ok = !model.is_empty() && model.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
            ok.then(|| Vehicle {
                model: Box::leak(model.to_ascii_lowercase().into_boxed_str()),
                shown: Box::leak((if shown.is_empty() { model } else { shown }).to_owned().into_boxed_str()),
            })
        })
        .collect()
}

fn list_path() -> Option<std::path::PathBuf> {
    if let Some(p) = std::env::var_os("LEONIDA_VEHICLES") {
        return Some(p.into());
    }
    let local = std::env::var_os("LOCALAPPDATA")?;
    Some(std::path::Path::new(&local).join("BananaTheftAuto").join("vehicles.txt"))
}

/// The list, read the first time it is asked for.
pub fn all() -> &'static [Vehicle] {
    static LIST: OnceLock<Vec<Vehicle>> = OnceLock::new();
    LIST.get_or_init(|| list_path().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| parse(&t)).unwrap_or_default())
}

/// The names the Spawn page cycles through.
pub fn shown() -> &'static [&'static str] {
    static SHOWN: OnceLock<Vec<&'static str>> = OnceLock::new();
    SHOWN.get_or_init(|| {
        let names: Vec<&'static str> = all().iter().map(|v| v.shown).collect();
        if names.is_empty() { vec!["(no vehicles.txt)"] } else { names }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_reads_models_and_names_and_skips_the_rest() {
        let v = parse("# cars\nSanchez\ninfernus2, Infernus Classic \n\nbad name\n,x\n");
        assert_eq!(v.len(), 2);
        assert_eq!((v[0].model, v[0].shown), ("sanchez", "Sanchez"));
        assert_eq!((v[1].model, v[1].shown), ("infernus2", "Infernus Classic"));
    }
}
