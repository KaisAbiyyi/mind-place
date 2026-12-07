# MP-R1-WP09 L evidence (fill in and return)

- SHA tested (`git rev-parse HEAD`):
- Date / Windows build:
- Archive: disposable (yes/no):
- Overall verdict (PASS / PARTIAL / FAIL / BLOCKED / PROVIDER_BLOCKED):

| Step | Claude | Gemini app | Notes (no IDs, addresses, secrets or chat text) |
| --- | --- | --- | --- |
| Compile and start | | | |
| Notification appeared, showed only the app name + Allow/Deny | | | |
| Choose chats notice for remote apps shown (EN and ID, Choose and Review steps) | | | |
| Allow on the notification connected the client | | | |
| Tools listed are curated_topics, topic_index, curated_node, curated_edges, memory_search, memory_fetch (no context_build, no curation_plan) | | | |
| context_build / curation_plan refused if tried | | | |
| Topic and note read | | | |
| Chat A found by memory_search | | | |
| Search hit carries a readable snippet from chat A | | | |
| Fake key shown masked (note, search snippet and fetched message) | | | |
| Private link shown masked (note, search snippet and fetched message) | | | |
| Search for the key's inner part / `admin`: snippet shows only markers | | | |
| `.env` password line shown masked (fetched message) | | | |
| Link with a password masked whole: no password, address or path left (fetched message) | | | |
| Whole-conversation read (`revision`) refused | | | |
| Read with `max_bytes` above 64 KiB refused; one message / small window works | | | |
| Current fact answered from a curated note (informational) | | | |
| Chat B not readable (notes and chat search) | | | |
| Deny on the notification refused the sign-in | | | |
| Notification disappeared after allowing in the app | | | |
| Revoke: next call fails | | | |
| Lock: next call fails | | | |
| After unlock + Start: client asked again by itself (yes/no) | | | |
| After unlock: needed the client's settings page (yes/no) | | | |
| After unlock: read works again | | | |
| Stale notification after Lock did nothing | | | |
| Redirect URI shape (Gemini: `/r/user_bound_custom-mcp-…`) | n/a | | |
| `tailscale funnel status` empty after clean-up | | | |

Values: `PASS`, `FAIL`, `NOT_RUN` (with reason), `PROVIDER_BLOCKED` (with evidence).
