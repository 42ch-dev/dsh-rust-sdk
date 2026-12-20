---
category: Added
---
- Add the optional `attach` feature: `AttachClient::connect` exchanges a running DSH web harness's launch token at `/connect` for an API cookie, opens the authenticated `/api/remote.mux` WebSocket, and exposes `list_sessions` (`session/list`) plus `follow_session` (`session/follow`, including the opening history snapshot and opt-in assistant streaming frames) as raw frames. The default stdio client and its method set are unchanged.
- Add `AttachConfig` (token redacted in `Debug`), `FollowOptions`, `FollowHandle`, and the typed `SessionSummary`/`AttachError` surface; document that only plain loopback `http://` web listeners are accepted and add an environment-gated live test (`DSH_WEB_ATTACH_URL` + `DSH_WEB_ATTACH_TOKEN`).
