//! Which public servers suit a group, best first. Nothing here does I/O.

use std::cmp::Reverse;

use crate::AccountId;
use crate::groups::{Grouping, ServerStrategy, pool_target};
use crate::roblox::GameServer;

/// The servers `strategy` would take, best first. `need` is how many accounts
/// are still to join, which only the best fit makes room for. `random(n)`
/// gives a number below `n`.
pub fn rank(
    servers: &[GameServer],
    strategy: ServerStrategy,
    need: u32,
    mut random: impl FnMut(usize) -> usize,
) -> Vec<&GameServer> {
    let room = match strategy {
        ServerStrategy::Off => return Vec::new(),
        ServerStrategy::BestFit => need.max(1),
        _ => 1,
    };
    let mut fit: Vec<&GameServer> = servers
        .iter()
        .filter(|s| s.playing.saturating_add(room) <= s.max_players)
        .collect();
    match strategy {
        ServerStrategy::Off => {}
        ServerStrategy::BestFit | ServerStrategy::Fullest => {
            fit.sort_by_key(|s| Reverse(s.playing));
        }
        ServerStrategy::Emptiest => fit.sort_by_key(|s| s.playing),
        ServerStrategy::Random => {
            for at in (1..fit.len()).rev() {
                fit.swap(at, random(at + 1).min(at));
            }
        }
    }
    fit
}

impl Grouping {
    /// Whether the group's pool gives the account its server.
    pub fn pooled(&self, group: &str, account: AccountId) -> bool {
        let target = self.config(group).and_then(|c| {
            let assigned = c.assigned.get(&account).copied();
            pool_target(self.pool(c.pool), c.mode, 0, assigned)
        });
        target.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::JobId;

    fn servers(playing: &[u32]) -> Vec<GameServer> {
        playing
            .iter()
            .enumerate()
            .map(|(at, &playing)| GameServer {
                job: JobId(uuid::Uuid::from_u128(at as u128)),
                playing,
                max_players: 10,
                ping_ms: None,
                fps: None,
                player_tokens: Vec::new(),
            })
            .collect()
    }

    fn counts(playing: &[u32], strategy: ServerStrategy, need: u32) -> Vec<u32> {
        let all = servers(playing);
        let ranked = rank(&all, strategy, need, |_| 0);
        ranked.iter().map(|s| s.playing).collect()
    }

    #[test]
    fn each_strategy_orders_the_servers_that_have_room() {
        let playing = [10, 8, 2, 7];
        assert_eq!(counts(&playing, ServerStrategy::BestFit, 3), [7, 2]);
        assert_eq!(counts(&playing, ServerStrategy::BestFit, 2), [8, 7, 2]);
        assert_eq!(counts(&playing, ServerStrategy::Fullest, 3), [8, 7, 2]);
        assert_eq!(counts(&playing, ServerStrategy::Emptiest, 3), [2, 7, 8]);
        // Every draw of 0 rotates the three.
        assert_eq!(counts(&playing, ServerStrategy::Random, 3), [2, 7, 8]);
        assert!(counts(&playing, ServerStrategy::Off, 1).is_empty());
        assert!(counts(&playing, ServerStrategy::BestFit, 11).is_empty());
        assert!(counts(&[], ServerStrategy::Random, 1).is_empty());
    }
}
