//! Raw form ids to form keys.

use crate::ir::FormKey;

/// Resolves the raw 32-bit form ids of a record to form keys.
///
/// The high byte of a raw id indexes the master list of the plugin that
/// stores it; one past the last master is that plugin itself. With the
/// master lists ([`FormResolver::with_masters`], from a MIR of records
/// revision 3 or later) every plugin of a load order resolves through its
/// own list: each DLC names the base master alone, so `0x01…` in the third
/// plugin is that plugin, never the second. Without them
/// ([`FormResolver::new`], an older MIR) a plugin's masters are taken to
/// be the plugins before it, which holds for a master alone and for a
/// master and one DLC.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FormResolver {
    plugins: Vec<String>,
    /// Each plugin's master list, lowercase, when known.
    masters: Option<Vec<Vec<String>>>,
}

impl FormResolver {
    /// A resolver for a load order (names lowercase), each plugin's masters
    /// taken to be the plugins before it.
    pub fn new(plugins: Vec<String>) -> Self {
        Self {
            plugins: plugins
                .into_iter()
                .map(|p| p.to_ascii_lowercase())
                .collect(),
            masters: None,
        }
    }

    /// A resolver for a load order with each plugin's own master list, in
    /// load order (names lowercased here).
    pub fn with_masters(plugins: Vec<(String, Vec<String>)>) -> Self {
        let (names, masters): (Vec<String>, Vec<Vec<String>>) = plugins
            .into_iter()
            .map(|(name, masters)| {
                (
                    name.to_ascii_lowercase(),
                    masters
                        .into_iter()
                        .map(|m| m.to_ascii_lowercase())
                        .collect(),
                )
            })
            .unzip();
        Self {
            plugins: names,
            masters: Some(masters),
        }
    }

    /// Whether each plugin's own master list is known.
    pub fn knows_masters(&self) -> bool {
        self.masters.is_some()
    }

    /// The load index of a plugin, by name (case does not matter).
    pub fn plugin_index(&self, name: &str) -> Option<usize> {
        let name = name.to_ascii_lowercase();
        self.plugins.iter().position(|p| *p == name)
    }

    /// The form a raw id stored in a record of plugin `owner` (its load
    /// index) names; `None` for the null id, an unknown owner, or a high
    /// byte past the owner's own index.
    pub fn resolve(&self, owner: usize, raw: u32) -> Option<FormKey> {
        if raw == 0 {
            return None;
        }
        let high = (raw >> 24) as usize;
        let plugin = match &self.masters {
            Some(lists) => {
                let masters = lists.get(owner)?;
                match high.cmp(&masters.len()) {
                    std::cmp::Ordering::Less => &masters[high],
                    std::cmp::Ordering::Equal => self.plugins.get(owner)?,
                    std::cmp::Ordering::Greater => return None,
                }
            }
            None => match high.cmp(&owner) {
                std::cmp::Ordering::Less => self.plugins.get(high)?,
                std::cmp::Ordering::Equal => self.plugins.get(owner)?,
                std::cmp::Ordering::Greater => return None,
            },
        };
        Some(FormKey::new(plugin, raw & 0x00FF_FFFF))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_byte_picks_the_master() {
        let r = FormResolver::new(vec!["Fallout3.esm".into(), "Anchorage.esm".into()]);
        assert_eq!(
            r.resolve(0, 0x0000_0abc),
            Some(FormKey::new("fallout3.esm", 0xabc))
        );
        assert_eq!(
            r.resolve(1, 0x0000_0abc),
            Some(FormKey::new("fallout3.esm", 0xabc))
        );
        assert_eq!(
            r.resolve(1, 0x0100_0abc),
            Some(FormKey::new("anchorage.esm", 0xabc))
        );
        assert_eq!(r.resolve(0, 0x0100_0abc), None);
        assert_eq!(r.resolve(0, 0), None);
        assert_eq!(r.plugin_index("ANCHORAGE.ESM"), Some(1));
        assert!(!r.knows_masters());
    }

    #[test]
    fn each_dlc_resolves_through_its_own_master_list() {
        let base = || vec!["FalloutNV.esm".to_owned()];
        let r = FormResolver::with_masters(vec![
            ("FalloutNV.esm".into(), vec![]),
            ("DeadMoney.esm".into(), base()),
            ("HonestHearts.esm".into(), base()),
        ]);
        assert!(r.knows_masters());
        // The third plugin's own forms are its own, not the second's.
        assert_eq!(
            r.resolve(2, 0x0100_0abc),
            Some(FormKey::new("honesthearts.esm", 0xabc))
        );
        assert_eq!(
            r.resolve(1, 0x0100_0abc),
            Some(FormKey::new("deadmoney.esm", 0xabc))
        );
        assert_eq!(
            r.resolve(2, 0x0000_0abc),
            Some(FormKey::new("falloutnv.esm", 0xabc))
        );
        // Past the plugin itself, and an unknown owner.
        assert_eq!(r.resolve(2, 0x0200_0abc), None);
        assert_eq!(r.resolve(3, 0x0000_0abc), None);
        // The prefix assumption gets the third plugin wrong.
        let old = FormResolver::new(vec![
            "FalloutNV.esm".into(),
            "DeadMoney.esm".into(),
            "HonestHearts.esm".into(),
        ]);
        assert_eq!(
            old.resolve(2, 0x0100_0abc),
            Some(FormKey::new("deadmoney.esm", 0xabc))
        );
    }
}
