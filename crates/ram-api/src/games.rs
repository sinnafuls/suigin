//! Games, servers, private server links and the player finder.

use std::net::IpAddr;

use async_trait::async_trait;
use ram_core::SecretString;
use ram_core::account::{Credential, JobId, JoinTarget, PlaceId, PrivateCode, UniverseId, UserId};
use ram_core::error::ApiError;
use ram_core::roblox::{Game, GameServer, JoinProbe, Page, PrivateServer, ServerOrder, User};
use ram_core::traits::{GamesApi, UsersApi};
use reqwest::{Url, header};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::auth::WireUser;
use crate::endpoints as at;
use crate::http::{Actor, Call, RobloxClient};
use crate::users::{Data, HEADSHOT_SIZE, Thumbnail};

/// Roblox accepts 10, 25, 50 or 100.
const SERVER_LIMIT: &str = "100";
const PRIVATE_SERVER_LIMIT: &str = "25";
/// assumed: the limit of the website's name box
const LONGEST_SERVER_NAME: usize = 50;
const THUMBNAIL_BATCH: usize = 100;
// shortcut: the player finder reads at most 10 pages (1000 servers); upgrade
// when users report misses in games with more servers than that.
const FINDER_PAGES: usize = 10;
const MAX_REDIRECTS: usize = 5;
const JOIN_CALL: &str = "Roblox.GameLauncher.joinPrivateGame(";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Paged<T> {
    data: Vec<T>,
    next_page_cursor: Option<String>,
}

impl<T> Paged<T> {
    fn page<U>(self, map: impl FnMut(T) -> Option<U>) -> Page<U> {
        Page {
            items: self.data.into_iter().filter_map(map).collect(),
            next: self.next_page_cursor.filter(|c| !c.is_empty()),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireServer {
    id: Uuid,
    #[serde(default)]
    playing: u32,
    #[serde(default)]
    max_players: u32,
    ping: Option<u32>,
    fps: Option<f32>,
    #[serde(default)]
    player_tokens: Vec<String>,
}

impl From<WireServer> for GameServer {
    fn from(wire: WireServer) -> Self {
        Self {
            job: JobId(wire.id),
            playing: wire.playing,
            max_players: wire.max_players,
            ping_ms: wire.ping,
            fps: wire.fps,
            player_tokens: wire.player_tokens,
        }
    }
}

/// Assumed shape.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WirePrivateServer {
    vip_server_id: Option<u64>,
    name: Option<String>,
    access_code: Option<String>,
    owner: Option<WireUser>,
    #[serde(default)]
    playing: u32,
    #[serde(default)]
    max_players: u32,
}

/// Assumed shape.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewJoinCode {
    join_code: Option<String>,
    link: Option<String>,
}

#[derive(Deserialize)]
struct WirePlace {
    id: u64,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlaceDetails {
    place_id: u64,
    name: String,
    builder: Option<String>,
    universe_id: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct AssetDetails {
    name: String,
    creator: Option<Creator>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Creator {
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UniverseOf {
    universe_id: Option<u64>,
}

// The search response is not documented anywhere we have. This shape is assumed
// and a live reply that differs is reported as `Malformed`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Search {
    search_results: Vec<SearchGroup>,
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
struct SearchGroup {
    #[serde(default)]
    contents: Vec<SearchItem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchItem {
    universe_id: Option<u64>,
    root_place_id: Option<u64>,
    name: Option<String>,
    creator_name: Option<String>,
    player_count: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JoinReply {
    status: Option<Value>,
    join_script: Option<JoinScript>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BanReply {
    status_data: Option<Value>,
}

/// Only an object or `true` under `creatorExperienceBan` counts as a ban.
fn ban_of(data: &Value) -> Option<String> {
    let ban = data.get("creatorExperienceBan")?;
    if !(ban.is_object() || ban.as_bool() == Some(true)) {
        return None;
    }
    let reason = ban
        .get("displayReason")
        .or_else(|| data.get("displayReason"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    // Text of the experience's creator: one short line of it.
    let reason = reason.chars().filter(|c| !c.is_control()).take(200);
    Some(reason.collect::<String>().trim().to_owned())
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct JoinScript {
    machine_address: Option<String>,
    udmux_endpoints: Option<Vec<Udmux>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Udmux {
    address: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TokenImage {
    request_id: String,
    #[serde(flatten)]
    image: Thumbnail,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShareLink {
    private_server_invite_data: Option<Invite>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Invite {
    link_code: Option<String>,
}

/// The access code in `Roblox.GameLauncher.joinPrivateGame(123, 'code', ...)`.
fn access_code(page: &str) -> Option<&str> {
    page.split(JOIN_CALL).skip(1).find_map(|rest| {
        let rest = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        let rest = rest.strip_prefix(',')?.trim_start().strip_prefix('\'')?;
        let code = rest.split_once('\'')?.0;
        let shaped = code.split('-').count() == 5
            && code.split('-').all(|part| {
                !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            });
        shaped.then_some(code)
    })
}

/// The code in a `roblox.com/share?code=…&type=Server` link.
fn share_code(text: &str) -> Option<String> {
    let url = Url::parse(text).ok()?;
    if !url.path().starts_with("/share") {
        return None;
    }
    url.query_pairs()
        .find(|(name, _)| name == "code")
        .map(|(_, code)| code.into_owned())
}

impl RobloxClient {
    async fn server_page(
        &self,
        actor: &mut Actor,
        place: PlaceId,
        order: ServerOrder,
        cursor: Option<&str>,
    ) -> Result<Page<GameServer>, ApiError> {
        let order = match order {
            ServerOrder::FewestPlayersFirst => "Asc",
            ServerOrder::MostPlayersFirst => "Desc",
        };
        let mut call = Call::new(at::PUBLIC_SERVERS)
            .id("{placeId}", place.0)
            .query("sortOrder", order)
            .query("limit", SERVER_LIMIT);
        if let Some(cursor) = cursor {
            call = call.query("cursor", cursor);
        }
        let found: Paged<WireServer> = self.fetch(actor, call, "server list").await?;
        Ok(found.page(|s| Some(s.into())))
    }

    /// The final game page, following redirects that stay on the same server.
    async fn game_page(
        &self,
        actor: &mut Actor,
        place: PlaceId,
        link_code: &str,
    ) -> Result<String, ApiError> {
        let call = Call::new(at::GAME_PAGE)
            .id("{placeId}", place.0)
            .query("privateServerLinkCode", link_code)
            .referer(at::WEB_REFERER)
            .secret(link_code);
        let mut reply = self.send(actor, &call).await?;
        for _ in 0..MAX_REDIRECTS {
            if !reply.status.is_redirection() {
                break;
            }
            let next = reply
                .headers
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|to| reply.url.join(to).ok())
                // Never carry the cookie to another host.
                .filter(|next| next.origin() == reply.url.origin() && self.trusts(next));
            let Some(next) = next else { break };
            reply = self.send_to(actor, &call, next).await?;
        }
        if reply.status.is_success() {
            Ok(reply.body)
        } else {
            Err(self.failure(&reply, actor, &call))
        }
    }

    async fn resolve_share_link(&self, actor: &mut Actor, code: &str) -> Result<String, ApiError> {
        let call = Call::new(at::RESOLVE_SHARE_LINK)
            .json(json!({ "linkId": code, "linkType": "Server" }))
            .origin(at::WEB_ORIGIN)
            .referer(at::WEB_REFERER)
            .secret(code);
        let found: ShareLink = self.fetch(actor, call, "share link").await?;
        // The values of `status` are unknown, so only the code is relied on.
        found
            .private_server_invite_data
            .and_then(|invite| invite.link_code)
            .filter(|code| !code.is_empty())
            .ok_or(ApiError::NotFound)
    }
}

#[async_trait]
impl GamesApi for RobloxClient {
    async fn search(&self, query: &str, cursor: Option<&str>) -> Result<Page<Game>, ApiError> {
        let query = query.trim();
        if query.is_empty() {
            return Err(ApiError::InvalidInput("Enter something to search for."));
        }
        let mut call = Call::new(at::SEARCH)
            .query("searchQuery", query)
            .query("sessionId", Uuid::new_v4().to_string())
            .query("pageType", "all");
        if let Some(cursor) = cursor {
            call = call.query("pageToken", cursor);
        }
        let found: Search = self
            .fetch(&mut Actor::anonymous(), call, "search results")
            .await?;
        let items = found
            .search_results
            .into_iter()
            .flat_map(|group| group.contents)
            .filter_map(|item| {
                Some(Game {
                    place: PlaceId(item.root_place_id?),
                    universe: item.universe_id.map(UniverseId),
                    name: item.name?,
                    creator: item.creator_name,
                    playing: item.player_count,
                })
            })
            .collect();
        Ok(Page {
            items,
            next: found.next_page_token.filter(|t| !t.is_empty()),
        })
    }

    async fn game(&self, who: Option<&Credential>, place: PlaceId) -> Result<Game, ApiError> {
        if let Some(who) = who {
            let call = Call::new(at::PLACE_DETAILS).query("placeIds", place.to_string());
            let found: Vec<PlaceDetails> = self
                .fetch(&mut Actor::of(who), call, "place details")
                .await?;
            let found = found
                .into_iter()
                .find(|p| p.place_id == place.0)
                .ok_or(ApiError::NotFound)?;
            return Ok(Game {
                place,
                universe: found.universe_id.map(UniverseId),
                name: found.name,
                creator: found.builder,
                playing: None,
            });
        }
        let call = Call::new(at::ASSET_DETAILS).id("{placeId}", place.0);
        let found: AssetDetails = self
            .fetch(&mut Actor::anonymous(), call, "place details")
            .await?;
        Ok(Game {
            place,
            // Optional here: the name is still worth showing without it.
            universe: self.universe_of(place).await.ok(),
            name: found.name,
            creator: found.creator.and_then(|c| c.name),
            playing: None,
        })
    }

    async fn universe_of(&self, place: PlaceId) -> Result<UniverseId, ApiError> {
        let call = Call::new(at::PLACE_UNIVERSE).id("{placeId}", place.0);
        let found: UniverseOf = self
            .fetch(&mut Actor::anonymous(), call, "universe")
            .await?;
        found.universe_id.map(UniverseId).ok_or(ApiError::NotFound)
    }

    async fn places_in(
        &self,
        universe: UniverseId,
        cursor: Option<&str>,
    ) -> Result<Page<Game>, ApiError> {
        let mut call = Call::new(at::UNIVERSE_PLACES)
            .id("{universeId}", universe.0)
            .query("sortOrder", "Asc")
            .query("limit", "100");
        if let Some(cursor) = cursor {
            call = call.query("cursor", cursor);
        }
        let found: Paged<WirePlace> = self.fetch(&mut Actor::anonymous(), call, "places").await?;
        Ok(found.page(|p| {
            Some(Game {
                place: PlaceId(p.id),
                universe: Some(universe),
                name: p.name,
                creator: None,
                playing: None,
            })
        }))
    }

    async fn servers(
        &self,
        who: Option<&Credential>,
        place: PlaceId,
        order: ServerOrder,
        cursor: Option<&str>,
    ) -> Result<Page<GameServer>, ApiError> {
        self.server_page(&mut Actor::maybe(who), place, order, cursor)
            .await
    }

    async fn private_servers(
        &self,
        who: &Credential,
        place: PlaceId,
        cursor: Option<&str>,
    ) -> Result<Page<PrivateServer>, ApiError> {
        let mut call = Call::new(at::PRIVATE_SERVERS)
            .id("{placeId}", place.0)
            .query("sortOrder", "Asc")
            .query("limit", PRIVATE_SERVER_LIMIT);
        if let Some(cursor) = cursor {
            call = call.query("cursor", cursor);
        }
        let found: Paged<WirePrivateServer> = self
            .fetch(&mut Actor::of(who), call, "private server list")
            .await?;
        // A server without an access code cannot be joined, so it is left out.
        Ok(found.page(|s| {
            Some(PrivateServer {
                id: s.vip_server_id,
                access_code: PrivateCode(s.access_code?),
                name: s.name.unwrap_or_default(),
                owner: s.owner.map(User::from),
                playing: s.playing,
                max_players: s.max_players,
            })
        }))
    }

    async fn create_private_server(
        &self,
        who: &Credential,
        universe: UniverseId,
        name: &str,
    ) -> Result<(), ApiError> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > LONGEST_SERVER_NAME {
            return Err(ApiError::InvalidInput(
                "A private server name is 1 to 50 characters.",
            ));
        }
        let call = Call::new(at::PRIVATE_SERVER_CREATE)
            .id("{universeId}", universe.0)
            .json(json!({ "name": name, "expectedPrice": 0 }));
        // The reply is not read: a success status is all that is known of it.
        self.ok(&mut Actor::of(who), call).await?;
        Ok(())
    }

    async fn renew_join_code(
        &self,
        who: &Credential,
        server: u64,
    ) -> Result<Option<SecretString>, ApiError> {
        let call = Call::new(at::PRIVATE_SERVER_UPDATE)
            .id("{vipId}", server)
            .json(json!({ "newJoinCode": true }));
        let new: NewJoinCode = self
            .fetch(&mut Actor::of(who), call, "private server")
            .await?;
        let fresh = new.link.or(new.join_code).filter(|s| !s.is_empty());
        Ok(fresh.map(SecretString::from))
    }

    async fn probe_server(
        &self,
        who: &Credential,
        place: PlaceId,
        job: JobId,
    ) -> Result<JoinProbe, ApiError> {
        let call = Call::new(at::JOIN_GAME_INSTANCE)
            .json(json!({ "gameId": job.to_string(), "placeId": place.0 }))
            .agent(at::GAME_JOIN_AGENT);
        let found: JoinReply = self.fetch(&mut Actor::of(who), call, "join reply").await?;
        let status = found
            .status
            .and_then(|s| s.as_i64().or_else(|| s.as_str()?.parse().ok()));
        Ok(match (status, found.join_script) {
            (Some(6), _) => JoinProbe::Full,
            (Some(11), _) => JoinProbe::Gone,
            (Some(12), _) => JoinProbe::NoAccess,
            (_, Some(script)) => {
                // UDMUX first: `MachineAddress` can be an internal 10.x address.
                let address = script
                    .udmux_endpoints
                    .into_iter()
                    .flatten()
                    .filter_map(|e| e.address)
                    .chain(script.machine_address)
                    .find_map(|a| a.parse::<IpAddr>().ok());
                JoinProbe::Reachable { address }
            }
            (Some(status), None) => JoinProbe::Other { status },
            (None, None) => return Err(ApiError::Malformed { what: "join reply" }),
        })
    }

    async fn experience_ban(
        &self,
        who: &Credential,
        place: PlaceId,
    ) -> Result<Option<String>, ApiError> {
        let call = Call::new(at::JOIN_GAME)
            .json(json!({ "placeId": place.0 }))
            .agent(at::GAME_JOIN_AGENT);
        let found: BanReply = self.fetch(&mut Actor::of(who), call, "join reply").await?;
        Ok(found.status_data.as_ref().and_then(ban_of))
    }

    async fn resolve_target(
        &self,
        who: &Credential,
        target: JoinTarget,
    ) -> Result<JoinTarget, ApiError> {
        let JoinTarget::PrivateServer {
            place,
            link_code,
            access_code: None,
        } = target
        else {
            return Ok(target);
        };
        let code = link_code.0.trim();
        if code.is_empty() {
            return Err(ApiError::InvalidInput("The private server link is empty."));
        }
        let mut actor = Actor::of(who);
        // A share link is joined by link code with an empty access code.
        let shared = |link: String| JoinTarget::PrivateServer {
            place,
            link_code: PrivateCode(link),
            access_code: Some(PrivateCode(String::new())),
        };
        if let Some(code) = share_code(code) {
            return Ok(shared(self.resolve_share_link(&mut actor, &code).await?));
        }
        let page = self.game_page(&mut actor, place, code).await?;
        if let Some(found) = access_code(&page) {
            let access_code = Some(PrivateCode(found.to_owned()));
            return Ok(JoinTarget::PrivateServer {
                place,
                link_code,
                access_code,
            });
        }
        // No code on the page: it may be a bare share code.
        match self.resolve_share_link(&mut actor, code).await {
            Ok(link) => Ok(shared(link)),
            Err(ApiError::Unexpected { .. } | ApiError::Malformed { .. }) => {
                Err(ApiError::NotFound)
            }
            Err(error) => Err(error),
        }
    }

    async fn find_player(
        &self,
        who: Option<&Credential>,
        place: PlaceId,
        user: UserId,
    ) -> Result<Option<GameServer>, ApiError> {
        let Some(wanted) = self.headshot_url(user).await? else {
            return Ok(None);
        };
        let mut actor = Actor::maybe(who);
        let mut cursor: Option<String> = None;
        for _ in 0..FINDER_PAGES {
            let mut page = self
                .server_page(&mut actor, place, ServerOrder::default(), cursor.as_deref())
                .await?;
            let tokens: Vec<(usize, &str)> = page
                .items
                .iter()
                .enumerate()
                .flat_map(|(i, s)| s.player_tokens.iter().map(move |t| (i, t.as_str())))
                .collect();
            let mut found = None;
            for batch in tokens.chunks(THUMBNAIL_BATCH) {
                // `requestId` carries the server's index back to us.
                let requests = batch
                    .iter()
                    .map(|(server, token)| {
                        json!({
                            "requestId": server.to_string(),
                            "type": "AvatarHeadShot",
                            "targetId": 0,
                            "token": token,
                            "size": HEADSHOT_SIZE,
                            "format": "png",
                        })
                    })
                    .collect();
                let call = Call::new(at::THUMBNAIL_BATCH).json(Value::Array(requests));
                let images: Data<TokenImage> = self
                    .fetch(&mut Actor::anonymous(), call, "player thumbnails")
                    .await?;
                found = images.data.into_iter().find_map(|i| {
                    let index = i.request_id.parse::<usize>().ok()?;
                    (i.image.url()? == wanted).then_some(index)
                });
                if found.is_some() {
                    break;
                }
            }
            if let Some(index) = found.filter(|i| *i < page.items.len()) {
                return Ok(Some(page.items.swap_remove(index)));
            }
            cursor = page.next;
            if cursor.is_none() {
                break;
            }
        }
        Ok(None)
    }
}
