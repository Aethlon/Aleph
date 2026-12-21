//! Multi-objective comparison for strategy populations.
//!
//! Dominance is strict: an arm dominates another only when it is at least as
//! good on every shared objective and strictly better on one. Objectives are
//! matched by name, so a missing objective never counts as a win.

use serde::{Deserialize, Serialize};

const EPS: f64 = 1e-9;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Objective {
    pub name: String,
    pub value: f64,
    pub maximize: bool,
}

impl Objective {
    pub fn maximize(name: &str, value: f64) -> Self {
        Self {
            name: name.to_string(),
            value,
            maximize: true,
        }
    }

    pub fn minimize(name: &str, value: f64) -> Self {
        Self {
            name: name.to_string(),
            value,
            maximize: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scored {
    pub id: String,
    pub objectives: Vec<Objective>,
}

fn at_least_as_good(a: &Objective, b: &Objective) -> bool {
    if a.maximize {
        a.value + EPS >= b.value
    } else {
        a.value <= b.value + EPS
    }
}

fn strictly_better(a: &Objective, b: &Objective) -> bool {
    if a.maximize {
        a.value > b.value + EPS
    } else {
        a.value + EPS < b.value
    }
}

/// `a` dominates `b`: no worse on every shared objective, better on one.
pub fn dominates(a: &Scored, b: &Scored) -> bool {
    let mut better = false;
    for objective in &a.objectives {
        let Some(other) = b
            .objectives
            .iter()
            .find(|candidate| candidate.name == objective.name)
        else {
            continue;
        };
        if !at_least_as_good(objective, other) {
            return false;
        }
        if strictly_better(objective, other) {
            better = true;
        }
    }
    better
}

/// The non-dominated ids, sorted. Equal arms are both kept.
pub fn front(members: &[Scored]) -> Vec<String> {
    let mut ids: Vec<String> = members
        .iter()
        .filter(|member| {
            !members
                .iter()
                .any(|other| other.id != member.id && dominates(other, member))
        })
        .map(|member| member.id.clone())
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// Successive non-dominated layers, rank 0 first.
pub fn ranks(members: &[Scored]) -> Vec<(String, usize)> {
    let mut remaining: Vec<Scored> = members.to_vec();
    let mut out: Vec<(String, usize)> = Vec::new();
    let mut rank = 0usize;
    while !remaining.is_empty() && rank <= members.len() {
        let layer = front(&remaining);
        if layer.is_empty() {
            break;
        }
        for id in &layer {
            out.push((id.clone(), rank));
        }
        remaining.retain(|member| !layer.contains(&member.id));
        rank += 1;
    }
    out.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arm(id: &str, success: f64, cost: f64) -> Scored {
        Scored {
            id: id.to_string(),
            objectives: vec![
                Objective::maximize("success", success),
                Objective::minimize("cost", cost),
            ],
        }
    }

    #[test]
    fn domination_requires_no_worse_and_one_better() {
        let a = arm("a", 0.8, 10.0);
        let b = arm("b", 0.7, 12.0);
        assert!(dominates(&a, &b));
        assert!(!dominates(&b, &a));
        // A trade-off is not domination.
        let c = arm("c", 0.9, 20.0);
        assert!(!dominates(&a, &c));
        assert!(!dominates(&c, &a));
    }

    #[test]
    fn equal_arms_are_both_on_the_front() {
        let members = vec![arm("a", 0.5, 5.0), arm("b", 0.5, 5.0)];
        assert_eq!(front(&members), vec!["a".to_string(), "b".to_string()]);
    }

    #[test]
    fn front_keeps_only_trade_offs() {
        let members = vec![
            arm("strong", 0.9, 30.0),
            arm("cheap", 0.6, 4.0),
            arm("dominated", 0.5, 50.0),
        ];
        assert_eq!(
            front(&members),
            vec!["cheap".to_string(), "strong".to_string()]
        );
    }

    #[test]
    fn ranks_peel_layers_deterministically() {
        let members = vec![
            arm("best", 0.9, 1.0),
            arm("mid", 0.6, 5.0),
            arm("worst", 0.1, 9.0),
        ];
        assert_eq!(
            ranks(&members),
            vec![
                ("best".to_string(), 0),
                ("mid".to_string(), 1),
                ("worst".to_string(), 2)
            ]
        );
    }

    #[test]
    fn a_missing_objective_never_counts_as_a_win() {
        let a = Scored {
            id: "a".into(),
            objectives: vec![Objective::maximize("success", 1.0)],
        };
        let b = Scored {
            id: "b".into(),
            objectives: vec![Objective::maximize("latency", 1.0)],
        };
        assert!(!dominates(&a, &b));
        assert!(!dominates(&b, &a));
    }
}
