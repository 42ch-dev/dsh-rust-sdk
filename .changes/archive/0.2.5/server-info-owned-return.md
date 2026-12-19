---
category: Changed
---
- `DeepSeekHarness::server_info()` now returns an owned `ServerInfo` clone, matching the owned return of `HarnessClient::server_info()` (which stays `Option<ServerInfo>` until initialization succeeds).
