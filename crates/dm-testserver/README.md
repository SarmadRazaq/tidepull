# dm-testserver

A small HTTP server for trying out Tidepull by hand and in the engine's tests. It listens
on 127.0.0.1 only and serves generated data, never files from the disk.

    cargo run -p dm-testserver
    cargo run -p dm-testserver -- --port 8099 --proxy-auth ann:secret

The first line printed is the base URL. Without `--port` a free port is chosen. Stop it
with Ctrl+C.

`SIZE` is a number of bytes, or a number followed by `k`, `m` or `g`. The last part of
the path is the file name and can be anything.

| Path | Behaviour |
|---|---|
| `/` | This list as text |
| `/file/SIZE/name.bin` | Normal file with ranges, ETag and Last-Modified |
| `/slow/SIZE/name.bin` | The same at 200 KB/s for each connection; more connections are faster |
| `/norange/SIZE/name.bin` | Ignores `Range`: one connection, cannot be resumed |
| `/nolength/SIZE/name.bin` | Chunked, no `Content-Length`, ignores `Range` |
| `/drops/SIZE/name.bin` | Every connection breaks after a quarter of the file (1 MB at most) |
| `/stall/SIZE/name.bin` | Every connection falls silent after half the file |
| `/changing/SIZE/name.bin` | 200 KB/s; content and ETag change each time `/change` is opened |
| `/change` | Makes all `/changing` files a new version |
| `/auth/SIZE/name.bin` | Basic authentication, user name `test`, password `test` |
| `/cookie/SIZE/name.bin` | 403 without the cookie `session=ok`, which `/page` sets |
| `/agent/SIZE/name.bin` | 403 unless the `User-Agent` starts with `Mozilla/` |
| `/referer/SIZE/name.bin` | 403 unless the `Referer` is `/page` |
| `/attachment/SIZE/x` | `Content-Disposition` with the name `from-server.zip` |
| `/form/SIZE/x` | The same, but only for `POST` |
| `/tone.wav` | Half a second of sound |
| `/page` | A page with links, a form, a blob, audio and video, for trying the browser add-on |
| `/redirect/N/SIZE/name.bin` | N redirects, then `/file/SIZE/name.bin` |
| `/redirect-loop` | Redirects to itself for ever |
| `/hostile/SIZE` | `Content-Disposition` that tries to leave the folder |
| `/limited/SIZE/name.bin` | 503 with `Retry-After: 5` above two connections |
| `/status/CODE` | An empty response with that status |

Options can be added to any file path: `?throttle=SIZE` (bytes per second for each
connection), `?drop=SIZE` (break each connection after that much), `?limit=N`
(connections at once), `?seed=N` (other content). Example:

    http://127.0.0.1:8099/file/100m/movie.mp4?throttle=500k

To see the "file changed" question: start `/changing/50m/a.bin`, stop it, open `/change`
in a browser, resume.

The same address also works as an HTTP `CONNECT` proxy, but only to this PC. With
`--proxy-auth` it asks for those credentials.
