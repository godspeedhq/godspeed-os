# 285. There are no users yet: a person is a folder and a set of capabilities

**Status: OPEN.** 2027-01-01. The design is `docs/filesystem-layout.md` 8 and 9, and until now had no entry here. Nothing of it is built but the folders.

A formatted drive has `/users/default` for the one person there is. The shell starts there, and anyone at the machine can do everything.

## What is decided

- **No administrator.** A user is a set of capabilities handed out at login. Somebody who looks after the machine was given more of them, and no name confers anything.
- **Folder capabilities come first.** Any program that can reach `fs` can read every file today, so a folder for each person would be separate in name only.
- **`os install` asks nothing about users** (`backlog/150`). Until there is a login, a name would promise a protection that is not there. With one, the first start asks who the machine is for,
  since whoever installs it may not be who uses it, and renames the one folder. So no account is left over.
- **That first person is given everything the machine can hand out**, since somebody has to be able to give it to others.

- **The folder stays `/users/default`** until there is a name for it (2027-01-01).

## Proposed, not decided

<!-- doc-command-ok: a mock-up of what is not built -->
```
gsh> users add ben
gsh> users give ben reboot
gsh> users give ben everything
```

- A new person has a folder of their own and nothing else. Nobody can give what they do not have.
- `users` is itself a capability: to add people, and to give and take away. It is all that looking after the machine means.
- Whoever has it can take from anyone who has it, the first person too. An exception for the first would be an administrator under another name. `users give ben everything` says so first.
- The last one who has it cannot lose it.
- Everyone sees their own capabilities. Whoever has `users` sees everybody's. That others cannot tell who has it is no protection, and nothing rests on it.
- A forgotten passphrase: the way back is the install stick, at the machine. So whoever can reach the machine can do the same, unless the drive is encrypted, which nothing does yet.

## The login, proposed

<!-- doc-command-ok: a mock-up of what is not built -->
```
GodspeedOS 1.0.0
username: anna
password:
gsh>
```

- It is a program of its own, and there is no shell until it is answered. The shell is then started with that person's capabilities, and never held more.
- Nothing is shown while a password is typed, and a wrong name and a wrong password get the same answer. Each wrong one makes the next wait longer.
- Somebody with no password is asked for none, and with one person on the machine and no password, it starts at `gsh>` as today.
- `logout` ends the session and its programs. `lock` keeps them, and asks for the password again.
- Over `remote` the key says who it is, and there is no password.
- What is kept of a password is a slow hash, in `/system/services/login/`, and only once folder capabilities keep every other program out of there.
- It protects a running machine. Somebody with the drive in their hands can read it, until drives are encrypted.

## What to build

1. Folder capabilities (`docs/filesystem-layout.md` 8), which change CLAUDE.md 7.10 and 13.6.
2. A login, and a session that is given one person's capabilities. A key for `remote` belongs to a person (`backlog/148`).
3. `users`, and the question at the first start.
