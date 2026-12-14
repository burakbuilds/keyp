# keyp

Keep your API keys in one encrypted place. Look them up when you need them, and let scripts and coding agents use them without seeing them.

## Install

macOS and Linux:

```sh
curl -fsSL https://raw.githubusercontent.com/burakbuilds/keyp/main/install.sh | sh
```

Windows, in PowerShell:

```powershell
irm https://raw.githubusercontent.com/burakbuilds/keyp/main/install.ps1 | iex
```

`keyp update` gets the latest release. There are prebuilt binaries for macOS (Apple silicon and Intel), Linux x86_64 (glibc 2.35 or newer) and Windows x86_64. Elsewhere, or to build it yourself, use a current stable Rust toolchain:

```sh
cargo install --locked --git https://github.com/burakbuilds/keyp keyp
```

The binaries are not signed by Apple, so on macOS the Keychain treats each new version as a new app and asks for your password once; choose **Always Allow**. This prompt comes from macOS and is separate from [`keyp confirm`](#touch-id-prompt). If you build from source and have a code signing certificate, sign after each build and the choice survives:

```sh
codesign --force --sign "<identity>" --identifier keyp ~/.cargo/bin/keyp
```

## Keys

```sh
keyp add            # paste a key
keyp ls             # list names, never values
keyp show openai    # print a key
keyp copy openai    # copy it; the clipboard is cleared after 30 seconds
keyp edit openai    # paste a new one
keyp rm openai      # delete it
```

`add` recognizes keys from common providers and names them for you. If you choose the name yourself, it asks before tying the key to a provider. For anything else it asks for a name and the API address, for example `https://api.acme.com`.

The vault is created the first time you add a key.

## Requests

Put `keyp run` before a `curl` command and leave the key out:

```sh
keyp run curl https://api.openai.com/v1/models
keyp run curl https://api.acme.com/items -d '{"name":"x"}' -H 'Content-Type: application/json'
```

keyp picks the key that belongs to the address and adds it on the way out. curl never receives it, and it is never sent anywhere else. If two keys share an address, choose with `keyp run --key <name> curl ...`.

## Coding agents

Paste this into your `AGENTS.md`, `CLAUDE.md` or similar:

```markdown
API keys are stored in keyp. Never ask for a key and never write one into a file.
- See which keys exist: `keyp ls`
- Call an API: `keyp run curl <full URL>` without any auth header
- Run an app that needs keys: `keyp serve -- <command>`
- If a key is missing, ask me to run `keyp add`
```

## Advanced

`keyp <command> --help` lists every flag.

### Apps

`serve` starts a proxy on your machine. The app gets a stand-in key and a local address, and keyp swaps in the real key on the way out.

```sh
keyp serve -- npm run dev          # the proxy stops with the app
keyp serve openai -- python app.py # only this key
keyp serve                         # keep it running and print the lines for your .env
```

For `openai` the app sees `OPENAI_API_KEY=keyp-...` and `OPENAI_BASE_URL=http://127.0.0.1:<port>/openai/v1`. Other keys follow the same pattern (`ACME_API_KEY`, `ACME_BASE_URL`), except `google` (`GOOGLE_GEMINI_BASE_URL`) and `github` (`GITHUB_API_URL`).

A plain `keyp serve` listens on port 47821, and its lines stay the same across restarts. Keys you add or edit are picked up without a restart.

If an app ignores the base URL, give it the real keys instead:

```sh
keyp serve --real-keys -- npm run dev
```

### .env files

```sh
keyp import .env --rewrite                    # values in .env become keyp://<name>
keyp serve --env-file .env -- npm run dev
```

`import` takes the variables of the known providers and those ending in `_KEY`, `_TOKEN`, `_SECRET` or `_PASSWORD`; `--all` takes every non-empty one. A key whose stored value differs is skipped unless you pass `--overwrite`.

### Providers and custom APIs

`openai`, `anthropic`, `google`, `openrouter`, `groq`, `mistral`, `deepseek`, `xai`, `github`, `stripe` and `elevenlabs` are known: keyp has their variable name, API address and auth header. Giving one of those addresses, with `--url` or when asked, brings the same settings under any name, and keyp does not silently save a key that looks like one provider's for another. For a second key from one of them:

```sh
keyp add openai-work --preset openai
```

For an API that does not use `Authorization: Bearer`, name the header:

```sh
keyp add acme --url https://api.acme.com --header x-api-key
```

`--env` changes the variable name, which defaults to `<NAME>_API_KEY`. A key without an API address can be shown and copied, but not used with `run` or the proxy.

### Touch ID prompt

keyp asks for Touch ID, your password or Windows Hello before it reveals a key. To turn that off, or back on:

```sh
keyp confirm off    # asks one last time
keyp confirm on
keyp confirm        # show the current setting
```

The setting is stored inside the encrypted vault and also applies to the desktop app.

### Servers and CI

A keychain vault needs a desktop session: it generally does not work over SSH on macOS, or on Linux without a Secret Service such as GNOME Keyring or KWallet. Use a passphrase vault there:

```sh
export KEYP_PASSPHRASE="$(cat /run/secrets/keyp)"    # creates a passphrase vault if there is none
keyp add openai < key.txt
keyp run curl https://api.openai.com/v1/models
```

Keys are typed at a prompt or piped in, never passed as arguments. `keyp init --passphrase` creates a passphrase vault interactively, `KEYP_HOME` moves the vault to another directory, and `rm` needs `-y` without a terminal. `KEYP_PASSPHRASE` is not passed on to the programs keyp starts.

### Desktop app

Everything works without it.

```sh
keyp gui install      # downloads the app for your version and checks its SHA-256
keyp gui              # open it
keyp gui uninstall    # remove it
```

On Linux it needs the Wayland client and xkbcommon libraries. To build it from a checkout instead (add `.exe` on Windows):

```sh
cargo build --release --manifest-path gui/Cargo.toml
keyp gui install --from gui/target/release/keyp-gui
```

## Security

- The vault is encrypted with [age](https://age-encryption.org) to a post-quantum key. That key is kept in the macOS Keychain, Windows Credential Manager or the Linux Secret Service, or encrypted with your passphrase. On macOS and Linux only your user can read the vault files.
- With a keychain vault, keyp asks for Touch ID or your password on macOS, or Windows Hello, only when a key would leave it or be sent somewhere new: `show`, `copy`, `serve --real-keys`, revealing or copying in the desktop app, and changing a key's API address or header. This is on by default; see [Touch ID prompt](#touch-id-prompt).
- `run` and `serve` otherwise never ask, so scripts and coding agents can use your APIs unattended without being able to read the keys.
- A copied key is marked so that clipboard history tools skip it.

Limits:

- The prompt gates keyp's own commands. It cannot stop malware running as your user.
- Any program running as your user can spend your API quota through `run` or `serve`.
- With `keyp confirm off`, any program running as your user, including a coding agent, can read every key with `keyp show`.
- There is no prompt on Linux, on Windows without Windows Hello set up, or for passphrase vaults.
- Anyone with your passphrase and the vault files can read every key.
- `serve --real-keys` gives the command the real keys.
- An API that echoes request headers back would show the real key to the caller.
- While `serve` runs without a command, any local process that has its token can use the served APIs. The token does not expire.

## License

[MIT](LICENSE)
