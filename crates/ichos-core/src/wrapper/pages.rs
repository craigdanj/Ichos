//! A plugin's control pages, ready for a host.

use super::ParamTable;
use crate::ControlPage;
use ichos_params::stable_hash;

/// One page of at most eight parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostPage {
    /// The same each time the plugin loads.
    pub id: u32,
    pub section: String,
    pub name: String,
    /// The hash of each knob's parameter.
    pub params: [Option<u32>; ControlPage::KNOBS],
}

/// Splits `pages` into eights and looks their parameters up. Without any,
/// every parameter gets a knob, in order (bypass excepted: DAWs have their
/// own button for it).
pub fn host_pages(pages: Vec<ControlPage>, table: &ParamTable) -> Vec<HostPage> {
    let pages = if pages.is_empty() {
        let all = table.iter().filter(|p| !table.is_bypass(p.hash()));
        vec![ControlPage::new("Controls", all.map(|p| p.id()))]
    } else {
        pages
    };
    let mut out: Vec<HostPage> = Vec::new();
    for page in pages {
        for (n, ids) in page.params.chunks(ControlPage::KNOBS).enumerate() {
            let name = match n {
                0 => page.name.clone(),
                n => format!("{} {}", page.name, n + 1),
            };
            let mut params = [None; ControlPage::KNOBS];
            for (slot, id) in params.iter_mut().zip(ids).filter(|(_, id)| !id.is_empty()) {
                let hash = stable_hash(id);
                *slot = table.by_hash(hash).map(|p| p.hash());
                if slot.is_none() && cfg!(debug_assertions) {
                    eprintln!("ichos: control page {name:?} has no parameter {id:?} to show");
                }
            }
            // `u32::MAX` means "none" to CLAP
            let mut id = stable_hash(&format!("{}/{name}", page.section));
            while id == u32::MAX || out.iter().any(|p| p.id == id) {
                id = id.wrapping_add(1);
            }
            out.push(HostPage {
                id,
                section: page.section.clone(),
                name,
                params,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ichos_params::{BoolParam, Param, Params};
    use std::sync::Arc;

    struct Many(Vec<BoolParam>);
    impl Params for Many {
        fn list(&self) -> Vec<&dyn Param> {
            self.0.iter().map(|p| p as &dyn Param).collect()
        }
    }

    const IDS: [&str; 10] = ["p0", "p1", "p2", "p3", "p4", "p5", "p6", "p7", "p8", "p9"];

    fn table(count: usize) -> ParamTable {
        let params = IDS[..count].iter().map(|id| BoolParam::new(id, "P", false));
        ParamTable::for_plugin(Arc::new(Many(params.collect()))).0
    }

    #[test]
    fn every_parameter_gets_a_knob_by_default() {
        let pages = host_pages(Vec::new(), &table(10));
        assert_eq!(pages.len(), 2);
        assert_eq!(
            (&*pages[0].name, &*pages[1].name),
            ("Controls", "Controls 2")
        );
        assert_eq!(pages[0].params[7], Some(stable_hash("p7")));
        assert_eq!(pages[1].params[1], Some(stable_hash("p9")));
        assert_eq!(pages[1].params[2], None, "bypass isn't one of them");
        assert!(host_pages(Vec::new(), &table(0)).is_empty());
    }

    #[test]
    fn a_plugins_own_pages_keep_their_gaps_and_order() {
        let pages = host_pages(
            vec![
                ControlPage::new("Mix", ["p3", "", "p1"]).in_section("Main"),
                ControlPage::new("Mix", ["p0"]).in_section("Main"),
            ],
            &table(4),
        );
        assert_eq!(pages[0].section, "Main");
        assert_eq!(
            pages[0].params[..4],
            [Some(stable_hash("p3")), None, Some(stable_hash("p1")), None]
        );
        assert_ne!(pages[0].id, pages[1].id, "even with the same name");
    }
}
