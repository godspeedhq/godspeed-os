<!-- SPDX-License-Identifier: Apache-2.0 -->
# gsh syntax highlighting for VS Code

Syntax highlighting for **gsh** (`.gsh`), the GodspeedOS shell language (`docs/scripting.md`). Bash highlighting
mis-colours gsh, whose keywords, operators and capture differ; this colours it as gsh.

It is a TextMate grammar plus language configuration, not a language server: colours, bracket matching, `#`
comment toggling and auto-closing pairs, but no completion or diagnostics (gsh already fails loudly when a script
runs). `.gsh` files also get a file icon, `icons/gsh.svg`; the other files in `icons/` are the candidates it was
chosen from.

## Install

No build step. Either:

- copy this folder to `~/.vscode/extensions/gsh-vscode` (`%USERPROFILE%\.vscode\extensions\gsh-vscode` on
  Windows) and fully restart VS Code, since a hand-copied extension is picked up only at startup; or
- package it: `npx @vscode/vsce package` in this folder, then `code --install-extension gsh-0.1.0.vsix`.

Open a `.gsh` file, such as `scripts/smoke.gsh` or one under `scripts/selfcheck/`: the status bar should say
`gsh`. If it does not, use "Configure File Association for '.gsh'" or add
`{ "files.associations": { "*.gsh": "gsh" } }` to your settings. A token left uncoloured is one your colour theme
does not style.

## Changing it

The grammar is `syntaxes/gsh.tmLanguage.json` (scope `source.gsh`); keywords and builtins are listed there, so
when the shell gains a keyword, add it there too. The same file works as a TextMate grammar in Sublime Text, Zed
and GitHub Linguist.
