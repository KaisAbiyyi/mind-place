# Connect Claude (claude.ai, desktop, mobile) to Mind Place

Claude on the web can read your Mind Place **curated memory** (topics, notes, links and short quotes) through remote access, and it can search **all your chats except the ones you keep private**, including chats you save later. Claude can only read, only after you finish the sharing step for it, and only after you allow each sign-in. Private chats stay invisible to it. Writing and bulk tools are not available to Claude on the web. Those stay with apps on your own computer.

## Before you start

- Mind Place is unlocked and **Sharing** is on (Connections).
- Tailscale is installed, connected and signed in. MagicDNS, HTTPS certificates and Funnel are allowed for your network. Connections > Advanced shows **Ready** after **Check again**.
- Your Claude plan can add custom connectors.

## Steps

1. In Mind Place, open **Connections > Advanced: let Claude and Gemini reach your memory**.
2. Tick the consent box and press **Start remote access**.
3. Under **Add a web app**, give it a name you will recognise (this name is the only thing shown when it asks to sign in), choose **Claude** and press **Create sign-in**. Leave **Sign in without a secret** off unless Claude refuses the secret.
4. Copy the **Server address**, **App ID** and **Secret**. The secret is shown only once.
5. Mind Place opens **Choose chats to keep private**. Every chat starts switched on; switch off the ones this app must not read, press **Review**, then **Allow and continue**. Nothing is readable until you do. If you closed the screen, press **Finish setup** next to the app under **Web apps with access**.
6. In Claude, open **Settings > Connectors > Add custom connector**. Paste the server address. Under advanced settings, paste the App ID as **Client ID** and the secret as **Client Secret**. Save, then press **Connect**.
7. Mind Place shows "<name> is waiting for you to allow it", in the app and as a Windows notification. Press **Allow**. Before you allow, check the name is the app you just connected.
8. In a Claude chat, ask it to use Mind Place, for example "list my Mind Place topics".

## What Claude can do

- `curated_topics`: list topics with accepted notes it may read.
- `topic_index`: the notes in one topic.
- `curated_node`: one note with its links and short quotes.
- `curated_edges`: the links between notes in one topic.
- `memory_search`: search your chats, with a short snippet per hit. Nothing is found in a private chat.
- `memory_fetch`: open one message, or a few around it, from a chat that is not private. A whole conversation cannot be read in one go, and each read returns at most 64 KiB of text.

Claude is told to use the notes first for what is true now, and the chats for details the notes do not hold.

Obvious secrets in returned text (API keys, tokens, passwords, private keys, links to your own network) are replaced with "[masked …]" before they leave your computer, including in search snippets. This is best-effort: keep private any chat that holds secrets you would not share with Anthropic.

## Private chats

One private list covers every web app you add this way, including ones you add later. A ChatGPT connection is separate and stays chat by chat. Change it with **Change private chats** next to an app, or with the switch **Don't share with AI apps on the web** in a chat's Info panel in Archive. A change takes effect on the next read. A note that quotes a private chat is hidden from web apps too. AI apps on your own computer can still read private chats.

A web app you added before this setting keeps the chats you allowed one by one until you finish the sharing step for it.

## Stopping and locking

Stop remote access, turn off Sharing or lock Mind Place, and the public address closes and every app is signed out. After you start again, Claude asks to sign in once more and you allow it. Revoke an app under **Web apps with access** to remove it for good.
