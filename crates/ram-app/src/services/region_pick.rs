//! The region lookup as the engine asks it, for a group's server strategy.

use std::net::IpAddr;

use async_trait::async_trait;
use ram_engine::{Located, RegionLookup};

use super::region::{Answer, Lookup, words};

#[derive(Default)]
pub(crate) struct GroupRegions(Lookup);

#[async_trait]
impl RegionLookup for GroupRegions {
    async fn region(&self, address: &str, format: &str, ip: IpAddr) -> Located {
        match self.0.place(address, ip).await {
            Answer::Found(place) => Located::Region(words(format, &place)),
            Answer::Unknown => Located::Unknown,
            Answer::Limited => Located::Limited,
        }
    }
}
