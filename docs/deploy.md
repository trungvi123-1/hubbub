# Putting Hubbub on a server

Hubbub is one executable with everything inside: the server, the web app and the plugin sandbox. Next to it you need PostgreSQL 15 or newer and, if you like, S3-compatible storage for files.

## With Docker

```sh
cp .env.example .env      # set HUBBUB_PUBLIC_URL and POSTGRES_PASSWORD
docker compose up --build --detach
```

The app listens on port 8080 of the machine itself, not on the network. A reverse proxy in front of it takes care of HTTPS. With [Caddy](https://caddyserver.com) that is the whole configuration, certificate included:

```
chat.example.com {
    reverse_proxy 127.0.0.1:8080
}
```

Then set `HUBBUB_PUBLIC_URL=https://chat.example.com` and `HUBBUB_TRUST_PROXY=true`. The proxy has to pass WebSocket connections on (`/ws`); Caddy does so by itself, nginx needs the `Upgrade` and `Connection` headers.

HTTPS is more than a lock in the address bar here. Browsers only hand out the microphone, the camera, notifications, secret chats and installing the app over HTTPS. The one exception is `localhost`.

## Without Docker

```sh
cargo xtask web                              # packs the web app into dist/
cargo build --release -p hubbub-server       # and builds it into the server
DATABASE_URL=postgres://… target/release/hubbub-server
```

The tables are created and updated when the server starts.

## Signing in with Google

This is optional. People then get in with one press, and new ones only have to pick a username.

1. Open [Clients in the Google Auth Platform](https://console.developers.google.com/auth/clients). Google only lets accounts with 2-step verification in. The first time, it asks for a project, for the name of your app and for a contact address, which everyone who signs in can see. As the audience, choose *External*.
2. Create a client of the type **Web application**. Under *Authorized redirect URIs* add your public address followed by `/api/auth/google/callback`, for example `https://chat.example.com/api/auth/google/callback`. On your own computer it is `http://localhost:8080/api/auth/google/callback`.
3. Google shows the secret of the client only this once. Download it as JSON and save it as `google.json` in the data folder, or copy both values into `HUBBUB_GOOGLE_CLIENT_ID` and `HUBBUB_GOOGLE_CLIENT_SECRET`. With Docker the variables are easier.
4. Restart the server. Its log says whether people can sign in with Google. With the JSON file it also warns you if Google does not know your address yet.

After a change at Google it can take from five minutes to a few hours until it works. Hubbub only asks for the name and the e-mail address.

People who have an account already connect Google to it with one press under *Settings › Devices and sign-in*. If they come with Google without having done that, they sign in with their password once, and are connected from then on. If you have closed sign-up, Google does not let strangers in either.

## Files in the cloud

Without further settings, files are kept in `HUBBUB_DATA_DIR`. To keep them in the cloud, create a **private** bucket and set the `HUBBUB_S3_…` variables from [`.env.example`](../.env.example). It works with Amazon S3, Cloudflare R2, Backblaze B2, MinIO and others that speak S3.

By default files go through the server, which checks on every download whether the person may see them. With `HUBBUB_S3_DIRECT=true` the server still checks, but hands out a signed link that works for 15 minutes, so the traffic goes straight to the bucket. For that, the bucket needs a CORS rule:

```json
[{
  "AllowedOrigins": ["https://chat.example.com"],
  "AllowedMethods": ["GET", "PUT"],
  "AllowedHeaders": ["*"]
}]
```

People can send files up to 2 GB, or less with `HUBBUB_MAX_FILE_MB`. Large files travel in parts of 8 MB, so a proxy that lets 10 MB through at once is enough (in nginx: `client_max_body_size 10m`).

## Calls

There is nothing to set up. Sound and pictures go straight from one device to the other where that is possible. Your server only introduces the devices to each other then, so calls cost it next to nothing.

Many mobile, company and home networks do not let devices reach each other. After a second and a half without a direct line, the two talk **through your server**, over a WebSocket, which works wherever Hubbub itself works. The devices encrypt everything between themselves, so your server passes on what it cannot open. As soon as there is a direct line, they move over to it. What this costs your server:

| | In and out, for every person whose call takes this way |
| --- | --- |
| Voice | about 80 kbit/s |
| Camera | up to 1.1 Mbit/s, and less on slow networks or with more people |
| Shared screen | up to 1.4 Mbit/s |

`HUBBUB_CALLS_THROUGH_SERVER=false` switches it off.

Two helpers make direct lines more likely:

- **STUN** tells a device which address it has on the internet. Hubbub uses a public one from Cloudflare. `HUBBUB_STUN` names others, and `none` switches it off, which is fine when everybody is in the same network.
- **TURN** passes a call on like your server does, but without the detour over TCP, so sound and pictures suffer less when a network loses packets. It is worth it when many people call each other. You have to run it yourself, for example with [coturn](https://github.com/coturn/coturn):

```
# /etc/turnserver.conf
use-auth-secret
static-auth-secret=<a long random text>
realm=chat.example.com
```

Then set `HUBBUB_TURN=turn:turn.example.com:3478` and the same text as `HUBBUB_TURN_SECRET`. Hubbub makes passwords from it that expire by themselves. Several addresses are separated by commas.

People in a call can find out each other's internet address, as in every app that connects devices directly. If you do not want that, `HUBBUB_CALLS_RELAY_ONLY=true` sends every call through your TURN server, or through Hubbub itself if you have none.

## Notifications

There is nothing to set up. The server signs notifications with a key that it derives from the master key, and hands them to the service of the browser in question (Google, Mozilla, Apple or Microsoft), sealed so that only the device can read them. It has to be able to reach the internet for that. If the master key changes, every device has to open Hubbub once before it hears anything again.

## The master key

People's API keys are encrypted before they are saved. The key for that comes from `HUBBUB_MASTER_KEY` or, if that is empty, from a file the server creates in the data folder at its first start. Back it up, and keep that backup away from the backups of the database. Without the key, everybody has to enter their API keys again, and devices have to sign up for notifications again. Nothing else is lost.

## More than one server

Start as many as you like behind a load balancer. They only have to share the database, `HUBBUB_MASTER_KEY` and the bucket. Messages travel between them through PostgreSQL, so there is no Redis or message queue to run, and it does not matter which server a person lands on.

There is one exception: devices whose call goes through the server have to meet on the same one. So let the load balancer choose by the number of the call for addresses of the form `/api/calls/<call>/relay/<device>`. In nginx:

```
map $uri $meeting_point {
    "~^/api/calls/(?<call>[^/]+)/relay/"  $call;
    default                               $request_id;
}
upstream hubbub {
    hash $meeting_point consistent;
    server 10.0.0.1:8080;
    server 10.0.0.2:8080;
}
```

- `/healthz` answers as long as the process is alive.
- `/readyz` answers when the database can be reached too. Use this one for the load balancer.
- Each server opens up to 32 database connections, and PostgreSQL allows 100 by default. Raise `max_connections` there before you start a third server.

## Backups

Two things matter: the database (`pg_dump`) and the files (the bucket or `HUBBUB_DATA_DIR`). Take the database first. Files that are not in it yet are cleaned up by themselves.

## Updating

Back up the database, then start the new version. It changes the tables by itself, and it does not matter how old the last one was. Apps that are open somewhere notice within a minute and reload when nobody is using them.

## Strangers

- `HUBBUB_SIGNUP_OPEN=false` closes sign-up once everybody is in.
- Leave `HUBBUB_ALLOW_PRIVATE_NETWORK` off when people you do not know can sign up. Otherwise they could point an AI connection or a plugin at addresses inside your network.
