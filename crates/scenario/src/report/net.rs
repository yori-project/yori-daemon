//! The network between the machines in report.json: its seed and what each end
//! of each link sent.

use serde::Serialize;

/// The network between the machines: its seed as a string
/// (a JSON number would lose digits in most readers), and each link.
#[derive(Serialize)]
pub(super) struct NetJson {
    seed: String,
    links: Vec<LinkJson>,
}

#[derive(Serialize)]
struct LinkJson {
    ends: [String; 2],
    /// What each end sent: `from`, `to`, and what happened to it.
    ways: Vec<WayJson>,
}

#[derive(Serialize)]
struct WayJson {
    from: String,
    to: String,
    arrived: u64,
    delivered: u64,
    lost: u64,
    cut: u64,
    overflowed: u64,
    unreachable: u64,
    refused: u64,
}

impl NetJson {
    pub(super) fn of(net: &crate::NetRecord) -> NetJson {
        let links = net
            .links
            .iter()
            .map(|l| LinkJson {
                ends: l.ends.clone(),
                ways: (0..2)
                    .map(|s| {
                        let c = l.ways[s];
                        WayJson {
                            from: l.ends[s].clone(),
                            to: l.ends[1 - s].clone(),
                            arrived: c.arrived,
                            delivered: c.delivered,
                            lost: c.lost,
                            cut: c.cut,
                            overflowed: c.overflowed,
                            unreachable: c.unreachable,
                            refused: c.refused,
                        }
                    })
                    .collect(),
            })
            .collect();
        NetJson { seed: net.seed.to_string(), links }
    }
}
