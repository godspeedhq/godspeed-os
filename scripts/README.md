# scripts/

The checks every build runs, the board image builds (`board.py`), and the programs that run on the PC while a board is
being tested. CLAUDE.md 5 lists the checks.

## Testing a board from the PC

One terminal each, from the repository's folder. Stop one with Ctrl+C (the console: Ctrl+]).

The board's console, over serial. Everything it prints is kept in `build/serial_output.log`, emptied at each start:

```
py scripts/board_console.py open --allow-danger
```

Boot the VisionFive 2 on the image just built, over the network and without touching its card (the console open as
above, the cable and the card in):

```
py scripts/board.py visionfive --development
py scripts/visionfive_netboot.py
```

The Pi 2 the same way, from a card made for it once (`docs/pi2-deploy.md`):

```
py scripts/board.py pi2 --development
py scripts/pi_netboot.py
```

An x86 machine whose firmware tries the network first (it needs Limine 12.12.0 in `build/x86-net`, and says so):

```
py scripts/board.py x86 --development
py scripts/x86_netboot.py
```

`net speed <this PC's address>:8080` on the board:

```
py scripts/speed_server.py
```

`upload <file> to http://<this PC's address>:8081/<name>` on the board:

```
py scripts/upload_server.py
```

`download http://<this PC's address>:8082/<name>` on the board, from the test files:

```
py -m http.server 8082 --directory osdev/fixtures
```
