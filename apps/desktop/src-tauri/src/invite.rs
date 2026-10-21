//! Invite codes: the server address and an access token in one string, so a friend pastes a
//! single thing into Voca. `voca-api token NAME --server URL` prints one, for example
//! `voca://connect?server=https%3A%2F%2Fvoca.example.com&token=voca_…`.
//!
//! The address goes through the same check as one typed into Settings (https, or plain http
//! only for this Mac), so an invite can't make Voca send a token where it otherwise wouldn't.

use crate::{app_state, settings};

const NOT_AN_INVITE: &str =
    "That invite code isn't complete. Copy the whole code and paste it again.";

#[derive(Debug, PartialEq)]
pub struct Invite {
    pub server_url: String,
    pub token: String,
}

/// Whether pasted text is an invite code rather than a plain access token.
pub fn is_invite(text: &str) -> bool {
    text.trim().starts_with("voca://")
}

pub fn parse(code: &str) -> Result<Invite, String> {
    let url = reqwest::Url::parse(code.trim()).map_err(|_| NOT_AN_INVITE.to_string())?;
    if url.scheme() != "voca" || url.host_str() != Some("connect") {
        return Err(NOT_AN_INVITE.to_string());
    }
    let (mut server, mut token) = (None, None);
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "server" => server = Some(value.into_owned()),
            "token" => token = Some(value.into_owned()),
            _ => {}
        }
    }
    let (Some(server), Some(token)) = (server, token) else {
        return Err(NOT_AN_INVITE.to_string());
    };
    let server_url = settings::normalize_server_url(&server);
    settings::validate_server_url(&server_url)?;
    let token = app_state::validated_access_token(&token)?.ok_or(NOT_AN_INVITE)?;
    Ok(Invite { server_url, token })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_address_and_token() {
        let invite = parse(
            "  voca://connect?server=https%3A%2F%2Fvoca.example.com%2F&token=voca_abc-DEF_123  ",
        )
        .unwrap();
        assert_eq!(
            invite,
            Invite {
                server_url: "https://voca.example.com".into(),
                token: "voca_abc-DEF_123".into(),
            }
        );
    }

    #[test]
    fn local_servers_work_too() {
        let invite =
            parse("voca://connect?server=http%3A%2F%2F127.0.0.1%3A8787&token=voca_x").unwrap();
        assert_eq!(invite.server_url, "http://127.0.0.1:8787");
    }

    #[test]
    fn never_points_a_token_at_plain_http_on_another_machine() {
        let error =
            parse("voca://connect?server=http%3A%2F%2Fevil.example.com&token=voca_x").unwrap_err();
        assert!(error.contains("https://"));
    }

    #[test]
    fn incomplete_or_foreign_codes_are_refused() {
        for code in [
            "voca://connect?server=https%3A%2F%2Fvoca.example.com",
            "voca://connect?token=voca_x",
            "voca://connect?server=https%3A%2F%2Fvoca.example.com&token=",
            "voca://other?server=https%3A%2F%2Fvoca.example.com&token=voca_x",
            "https://voca.example.com/?token=voca_x",
            "voca://",
        ] {
            assert!(parse(code).is_err(), "{code}");
        }
    }

    #[test]
    fn tells_invites_from_tokens() {
        assert!(is_invite(" voca://connect?server=x&token=y"));
        assert!(!is_invite("voca_abc"));
    }
}
