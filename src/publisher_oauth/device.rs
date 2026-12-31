//! Device authorization never binds a callback listener on the publisher.
use super::*;

const GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:device_code";

#[derive(Deserialize)]
struct Authorization {
    device_code: String,
    user_code: String,
    verification_uri: Url,
    verification_uri_complete: Option<Url>,
    expires_in: u64,
    interval: Option<u64>,
}

impl Authorization {
    // Only display a complete link carrying this exact, public user code.
    // Some legacy relays only return the manual entry page.
    fn verification_link(&self) -> &Url {
        self.verification_uri_complete
            .as_ref()
            .filter(|url| {
                url.query_pairs().eq([(
                    std::borrow::Cow::Borrowed("user_code"),
                    std::borrow::Cow::Borrowed(self.user_code.as_str()),
                )])
            })
            .unwrap_or(&self.verification_uri)
    }

    fn validate(&self, issuer: &Url) -> Result<()> {
        let valid_complete = self.verification_uri_complete.as_ref().is_none_or(|uri| {
            uri.origin() == issuer.origin()
                && uri.path() == self.verification_uri.path()
                && uri.username().is_empty()
                && uri.password().is_none()
                && uri.fragment().is_none()
        });
        if !(32..=256).contains(&self.device_code.len())
            || !self.device_code.bytes().all(|byte| byte.is_ascii_graphic())
            || !(1..=64).contains(&self.user_code.len())
            || !self
                .user_code
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            || !same_origin_endpoint(issuer, &self.verification_uri)
            || !valid_complete
            || !(1..=600).contains(&self.expires_in)
            || !self
                .interval
                .is_none_or(|interval| (1..=600).contains(&interval))
        {
            return Err("authorization server returned an invalid device authorization".into());
        }
        Ok(())
    }
}

enum Poll {
    Pending,
    SlowDown,
    Complete(Token),
}

fn decode_poll(response: Response<Bytes>) -> Result<Poll> {
    if response.status().is_success() {
        return decode_json(response).map(Poll::Complete);
    }
    if matches!(
        response.status(),
        StatusCode::BAD_REQUEST | StatusCode::TOO_MANY_REQUESTS
    ) && let Ok(error) = serde_json::from_slice::<OAuthFailure>(response.body())
    {
        return match error.error.as_str() {
            "authorization_pending" => Ok(Poll::Pending),
            "slow_down" => Ok(Poll::SlowDown),
            "access_denied" => Err("device login was declined in the browser".into()),
            "expired_token" => Err("device code expired; run ssmcp again to get a new code".into()),
            _ => Err("device authorization was rejected; start a new login".into()),
        };
    }
    Err(format!("device token endpoint returned HTTP {}", response.status()).into())
}

#[derive(Debug)]
struct PollInterval(u64);

impl PollInterval {
    fn slow_down(&mut self) {
        self.0 = self.0.saturating_add(5);
    }

    fn connection_timeout(&mut self) {
        self.0 = self.0.saturating_mul(2);
    }
}

pub(super) async fn authorize(
    session: &Session,
    metadata: Metadata,
    endpoint: Url,
    browser: Browser,
) -> Result<Saved> {
    let registration: Registration = if let Some(approved) = &session.terminal_profile {
        Registration {
            client_id: approved.enrolled_client().into(),
        }
    } else {
        let registration_endpoint = metadata
            .registration_endpoint
            .ok_or("this server does not advertise client registration for device login")?;
        session
        .json(
            Method::POST,
            registration_endpoint,
            Some((
                "application/json",
                serde_json::json!({
                    "client_name": if session.scope == "mcp" {"SSMCP Route"} else {"SSMCP Publisher"}, "redirect_uris":[],
                    "token_endpoint_auth_method":"none",
                    "grant_types":[GRANT_TYPE,"refresh_token"], "response_types":[]
                })
                .to_string(),
            )),
        )
        .await?
    };
    if !valid_value(&registration.client_id) {
        return Err("invalid OAuth client ID".into());
    }
    let device_name = session
        .device_name
        .clone()
        .or_else(|| {
            hostname::get()
                .ok()
                .and_then(|name| name.into_string().ok())
        })
        .filter(|name| !name.is_empty() && name.len() <= 100 && !name.chars().any(char::is_control))
        .unwrap_or_else(|| "SSMCP Publisher".into());
    let mut form = vec![
        ("client_id", registration.client_id.as_str()),
        ("resource", session.resource.as_str()),
        ("scope", session.scope),
        ("device_name", device_name.as_str()),
    ];
    if browser.is_mobile() {
        form.push(("approval_mode", "mobile"));
    }
    if let Some(approved) = &session.terminal_profile {
        let [_, marker] = approved
            .request_parameters(&registration.client_id)
            .map_err(|_| "Meter device client does not match its explicitly enrolled role")?;
        form.push(marker);
    }
    let authorization: Authorization = session
        .json(
            Method::POST,
            endpoint,
            Some((
                "application/x-www-form-urlencoded",
                serde_urlencoded::to_string(form)?,
            )),
        )
        .await?;
    authorization.validate(&session.issuer)?;
    let link = authorization.verification_link();
    let _prompt = session.present(&authorization.user_code, link, authorization.expires_in)?;
    if browser.is_terminal() {
        let relay = session.requested.origin().ascii_serialization();
        let event_type = if browser.is_mobile() {
            "mobile_confirmation"
        } else {
            "device_code"
        };
        crate::client::desktop::event(|| {
            serde_json::json!({
                "type": event_type,
                "relay": relay,
                "code": authorization.user_code,
                "url": link,
                "expires_in": authorization.expires_in,
            })
        });
        if browser.is_mobile() {
            eprintln!(
                "Relay: {relay}\nMobile confirmation sent to SSMCP Android for device {}.\nExpires in {} seconds.",
                authorization.user_code, authorization.expires_in
            );
        } else {
            use crate::client::setup::tr;
            eprintln!(
                "{}: {relay}\n{}: {}\n{}: {}",
                tr("Relay", "中继"),
                tr("Device code", "授权码"),
                authorization.user_code,
                tr("Verification link", "授权链接"),
                link,
            );
            if let Some(qr) = crate::qr::render_terminal(link.as_str()) {
                eprintln!(
                    "{}:\n{qr}",
                    tr(
                        "Scan QR code (SSMCP Android or camera)",
                        "扫描二维码授权（支持 SSMCP 安卓版扫码）"
                    )
                );
            }
            eprintln!(
                "{}\n{} {} {}",
                tr(
                    "Open the link or scan the QR code, then confirm the code and device:",
                    "打开链接或使用 SSMCP 安卓版扫码，核对授权码与设备后确认登录："
                ),
                tr("Expires in", "有效期"),
                authorization.expires_in,
                tr("seconds.", "秒。")
            );
        }
    }
    let expires = authorization.expires_in;
    let poll = async {
        let mut interval = PollInterval(authorization.interval.unwrap_or(5));
        loop {
            tokio::time::sleep(Duration::from_secs(interval.0)).await;
            let response = request(
                &session.tls,
                &session.trust,
                false,
                "device token endpoint",
                Method::POST,
                &metadata.token_endpoint,
                oauth_tunnel_connect_for_url(
                    &session.requested,
                    &metadata.token_endpoint,
                    session.tunnel_connect.as_ref(),
                ),
                Some((
                    "application/x-www-form-urlencoded",
                    serde_urlencoded::to_string([
                        ("grant_type", GRANT_TYPE),
                        ("device_code", authorization.device_code.as_str()),
                        ("client_id", registration.client_id.as_str()),
                        ("resource", session.resource.as_str()),
                    ])?,
                )),
            )
            .await;
            let response = match response {
                Ok(response) => response,
                Err(error)
                    if error.is::<tokio::time::error::Elapsed>()
                        || error
                            .downcast_ref::<io::Error>()
                            .is_some_and(|error| error.kind() == io::ErrorKind::TimedOut) =>
                {
                    interval.connection_timeout();
                    continue;
                }
                Err(error) => return Err(error),
            };
            match decode_poll(response)? {
                Poll::Pending => {}
                Poll::SlowDown => interval.slow_down(),
                Poll::Complete(token) => return saved(registration.client_id, token),
            }
        }
    };
    tokio::select! {
        result = timeout(Duration::from_secs(expires), poll) =>
            result.map_err(|_| "device code expired; run ssmcp again to get a new code")?,
        _ = crate::shutdown() => Err("device login cancelled".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn authorization() -> Authorization {
        Authorization {
            device_code: "x".repeat(43),
            user_code: "ABCD-EFGH".into(),
            verification_uri: Url::parse("https://relay.example/oauth/device").unwrap(),
            verification_uri_complete: Some(
                Url::parse("https://relay.example/oauth/device?user_code=ABCD-EFGH").unwrap(),
            ),
            expires_in: 600,
            interval: None,
        }
    }

    #[test]
    fn verification_urls_and_terminal_code_are_validated() {
        let issuer = Url::parse("https://relay.example/").unwrap();
        assert!(authorization().validate(&issuer).is_ok());
        let mut value = authorization();
        value.verification_uri_complete =
            Some(Url::parse("https://other.example/oauth/device").unwrap());
        assert!(value.validate(&issuer).is_err());
        value = authorization();
        value.verification_uri =
            Url::parse("https://relay.example/oauth/device?device_code=secret").unwrap();
        assert!(value.validate(&issuer).is_err());
        value = authorization();
        value.user_code = "ABCD\x1b[0m".into();
        assert!(value.validate(&issuer).is_err());
        value = authorization();
        value.expires_in = 0;
        assert!(value.validate(&issuer).is_err());
    }

    #[test]
    fn complete_link_only_prefills_the_displayed_code() {
        let mut value = authorization();
        assert_eq!(
            value.verification_link().query(),
            Some("user_code=ABCD-EFGH")
        );
        for query in [
            "user_code=wrong",
            "device_code=secret",
            "user_code=ABCD-EFGH&next=elsewhere",
        ] {
            value
                .verification_uri_complete
                .as_mut()
                .unwrap()
                .set_query(Some(query));
            assert_eq!(value.verification_link(), &value.verification_uri);
        }
        value.verification_uri_complete = None;
        assert_eq!(value.verification_link(), &value.verification_uri);
    }

    #[test]
    fn poll_only_retries_pending_and_slow_down() {
        let response = |code: &str| {
            Response::builder()
                .status(400)
                .body(Bytes::from(serde_json::json!({"error":code}).to_string()))
                .unwrap()
        };
        assert!(matches!(
            decode_poll(response("authorization_pending")).unwrap(),
            Poll::Pending
        ));
        assert!(matches!(
            decode_poll(response("slow_down")).unwrap(),
            Poll::SlowDown
        ));
        for error in [
            "access_denied",
            "expired_token",
            "invalid_client",
            "invalid_grant",
        ] {
            assert!(decode_poll(response(error)).is_err());
        }
        let mut interval = PollInterval(5);
        interval.slow_down();
        assert_eq!(interval.0, 10);
        interval.connection_timeout();
        assert_eq!(interval.0, 20);
        interval.slow_down();
        assert_eq!(interval.0, 25);
    }
}
