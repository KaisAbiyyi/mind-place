# Connect the Gemini app to Mind Place

The Gemini app can read your Mind Place **curated memory** (topics, notes, links and short quotes) through remote access, and it can search **all your chats except the ones you keep private**, including chats you save later. It can only read, only after you finish the sharing step for it, and only after you allow each sign-in. Private chats stay invisible to it. Writing and bulk tools stay with apps on your own computer. Chat reads are one message or a few around it at a time (at most 64 KiB), and obvious secrets and private links are masked before text leaves your computer, best-effort: keep private any chat that holds secrets you would not share with Google.

## Before you start

- Mind Place is unlocked, **Sharing** is on, and Connections > Advanced shows **Ready** (Tailscale with MagicDNS, HTTPS certificates and Funnel).
- Your Google account shows MCP connectors (Connected Apps). If it does not, Google has not enabled the feature for the account, and Mind Place cannot change that.

## Steps

1. In Mind Place, open **Connections > Advanced**, tick the consent box and press **Start remote access**.
2. Under **Add a web app**, give it a name, choose **Gemini** and press **Create sign-in**. Copy the **Server address**, **App ID** and **Secret**; the secret is shown only once.
3. Mind Place opens **Choose chats to keep private**. Every chat starts switched on; switch off the ones Gemini must not read, press **Review**, then **Allow and continue**. The private list is shared by every web app you add this way. A ChatGPT connection is separate and stays chat by chat. AI apps on your own computer can still read private chats.
4. In the Gemini app, add an MCP connector, choose the **pre-registered client** option, and paste the server address, App ID (Client ID) and Secret (Client Secret). Connect.
5. **Be quick:** Gemini waits only a short time. Mind Place shows a Windows notification "<name> is waiting for you to allow it" with **Allow** and **Deny**. Press **Allow** there, or in Connections.
6. Ask Gemini to use Mind Place, for example "what topics are in my Mind Place?".

The return address Gemini uses must look like `https://oauth-redirect.googleusercontent.com/r/user_bound_custom-mcp-…`. Mind Place refuses any other Google address.

## After Lock

Lock signs every app out, and Gemini then needs its connect step again (see [`MP-R1-WP09-gemini-reconnect-T11.md`](../qualification/MP-R1-WP09-gemini-reconnect-T11.md)). Unlock, start remote access, reconnect in Gemini and allow the sign-in from the notification.
