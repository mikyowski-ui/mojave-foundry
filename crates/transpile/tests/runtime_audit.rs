//! The storyline audit's probe takes the runtime-state functions by their
//! stand-ins (a reputation, a perk, the player's faction, a leveled actor
//! list, a map marker, a form list): each is classified by the real
//! lowering, not left a fallback for want of a record to name.

use std::collections::{BTreeMap, BTreeSet};

use transpile::audit::{Auditor, Class, Context, Forms, Host, Site};
use transpile::ir::{Call, Expr, FormKey, Func, FuncId, RefExpr};

struct Sigs(BTreeMap<FormKey, String>);

impl Forms for Sigs {
    fn sig(&self, form: &FormKey) -> Option<&str> {
        self.0.get(form).map(String::as_str)
    }
    fn base_sig(&self, _: &FormKey) -> Option<&str> {
        Some("STAT")
    }
}

fn game(id: u32) -> FormKey {
    FormKey::new("game.esm", id)
}

fn site(name: &str, context: Context, on: Option<RefExpr>, args: Vec<Expr>) -> Site {
    Site {
        name: name.to_owned(),
        context,
        host: Host::Object,
        verdict: None,
        call: Some(Call {
            func: Func::Known(FuncId::named(name).expect("a table function")),
            on,
            args,
        }),
    }
}

#[test]
fn the_probe_classifies_the_runtime_functions() {
    let auditor = Auditor::new(&BTreeSet::new(), &BTreeSet::new()).expect("the probe builds");
    let rep = game(0x10);
    let perk = game(0x11);
    let faction = game(0x12);
    // The player's faction keeps its own stand-in (local id 0x01B2A4).
    let player_faction = game(0x01_B2A4);
    let list = game(0x14);
    let marker = game(0x15);
    let forms = Sigs(
        [
            (rep.clone(), "REPU"),
            (perk.clone(), "PERK"),
            (faction.clone(), "FACT"),
            (player_faction.clone(), "FACT"),
            (list.clone(), "LVLN"),
            (marker.clone(), "REFR"),
        ]
        .into_iter()
        .map(|(k, v)| (k, v.to_owned()))
        .collect(),
    );
    let s = Context::Statement;
    let v = Context::Value;
    let player = Some(RefExpr::Player);
    let mut sites = vec![
        site(
            "AddReputation",
            s,
            None,
            vec![Expr::Form(rep.clone()), Expr::Int(1), Expr::Int(2)],
        ),
        site(
            "GetReputationThreshold",
            v,
            None,
            vec![Expr::Form(rep.clone()), Expr::Int(1)],
        ),
        site("HasPerk", v, player.clone(), vec![Expr::Form(perk.clone())]),
        site("AddPerk", s, player.clone(), vec![Expr::Form(perk.clone())]),
        site(
            "AddToFaction",
            s,
            player.clone(),
            vec![Expr::Form(faction.clone()), Expr::Int(0)],
        ),
        site(
            "SetEnemy",
            s,
            None,
            vec![
                Expr::Form(faction.clone()),
                Expr::Form(player_faction.clone()),
            ],
        ),
        site(
            "ShowMap",
            s,
            None,
            vec![Expr::Ref(RefExpr::Placed(marker.clone()))],
        ),
        site(
            "SetActorValue",
            s,
            player.clone(),
            vec![Expr::Int(43), Expr::Int(50)],
        ),
        site(
            "PlaceLeveledActorAtMe",
            s,
            None,
            vec![Expr::Form(list.clone())],
        ),
    ];
    auditor.classify(&mut sites, &forms, 2);
    let classes: Vec<(String, Class, String)> = sites
        .iter()
        .map(|s| {
            let v = s.verdict.clone().expect("classified");
            (s.name.clone(), v.class, v.reason)
        })
        .collect();
    for (name, class, reason) in &classes {
        let expected = match name.as_str() {
            // A spawn needs the layer's PIDs.
            "PlaceLeveledActorAtMe" => Class::SupportedGivenFacts,
            _ => Class::Supported,
        };
        assert_eq!(*class, expected, "{name}: {reason}");
    }
}
