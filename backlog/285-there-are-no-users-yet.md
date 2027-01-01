# 285. There are no users yet: a person is a folder and a set of capabilities

**Status: OPEN.** 2027-01-01. The design is `docs/filesystem-layout.md` 8 and 9, and until now had no entry here. Nothing of it is built but the folders.

A formatted drive has `/users/default` for the one person there is. The shell starts there, and anyone at the machine can do everything.

## What is decided

- **No administrator.** A user is a set of capabilities handed out at login. Somebody who looks after the machine was given more of them, and no name confers anything.
- **Folder capabilities come first.** Any program that can reach `fs` can read every file today, so a folder for each person would be separate in name only.
- **`os install` asks nothing about users** (`backlog/150`). Until there is a login, a name would promise a protection that is not there. With one, the first start asks who the machine is for,
  since whoever installs it may not be who uses it, and renames the one folder. So no account is left over.
- **That first person is given everything the machine can hand out**, since somebody has to be able to give it to others.

- **The prompt does not name the person**: it is `gsh>` at the machine. Logged in from another machine it begins with this one's name, `t630 gsh>`, so that a command is not given to the wrong one.
  Not `t630@gsh>`: what is before an `@` is a person, and after it a place. So a machine needs a name, which is asked for at the first start.
- **The words are `grant` and `revoke`**, and `users caps` lists everything that can be granted and who has it, so nobody has to remember it.
- **No user is on a machine unless somebody there made it.** A name that is on every machine is one that can be attacked everywhere.
- **Groups**, made by the people of the machine; none comes with the system. A group is not somebody: it has no password and cannot log in. There are no groups inside groups, since that is where
  nobody can tell any more who can do what.
- **The folder stays `/users/default`** until there is a name for it (2027-01-01).

## Proposed, not decided

<!-- doc-command-ok: a mock-up of what is not built -->
```
gsh> users add ben
gsh> users grant power to ben
gsh> users grant everything to ben
```

- A new person has a folder of their own and nothing else. Nobody can give what they do not have.
- `users` is itself a capability: to add people, and to grant and revoke. It is all that looking after the machine means.
- Whoever has it can take from anyone who has it, the first person too. An exception for the first would be an administrator under another name. `users grant everything to ben` says so first.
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
- A password is not kept: what is kept is what Argon2id makes of it, with a salt of its own and the settings used, in `/system/services/login/`, and only once folder capabilities keep every other program out of there.
- It protects a running machine. Somebody with the drive in their hands can read it, until drives are encrypted.

## What can be given, proposed

The kernel has 13 privileges and the shell holds 7. They are for programs, and a person is given words that say what can be done:

| Word | What it allows |
|------|----------------|
| `power` | restart the machine and turn it off |
| `services` | stop and restart services |
| `packages` | install and remove packages |
| `drives` | flash, reset and label drives |
| `network` | use the network |
| `settings` | change the machine's settings |
| `status` | see what runs and what is in the machine |
| `users` | add people, and grant and revoke all of this |

`everything` is all of them. Besides these, one file, folder, service, app or device is granted with the same command:

<!-- doc-command-ok: a mock-up of what is not built -->
```
users                                     users create group family [with network,status]
users add ben                             users remove group family
users remove ben [delete files]           users add ben to family
users password [for ben]                  users remove ben from family
users caps [ben | family]
users grant <capability> to <ben | family> [readonly] [for 1 hour]
users revoke <capability> from <ben | family>

gsh> users caps ben
  CAPABILITY   FROM
  network      family
  status       family
  power        granted by anna
```

- Leaving a group takes back what the group gave and nothing else. A change to a group is a change for everybody in it.
- A group and a person cannot have the same name, so `to family` needs no other word.
- `everything` and `users` in a group are warned about first.
- `root`, `admin`, `administrator`, `guest` and `default` are refused as names of people.
- Every grant, revoke, login and wrong password is in `events log`, and never what was typed.
- `users remove ben` keeps the files and says where they are. `users remove ben delete files` erases `/users/ben` too, after a question that says how much is there. Files of theirs in other places stay.
- **Open:** whether `logout` stops what that person left running (proposed: yes, and `lock` does not).
- The kernel needs nothing new: each is a resource that a service owns (CLAUDE.md 7.10), as an open file and a USB device are today. Its owner says what the rights on it are, and checks them.
- A folder: folder capabilities, below. A service: the supervisor would own one resource for each, since `SERVICE_CONTROL` today is for all of them. An app: that it may be started; what the app itself
  may do was approved when it was installed, and is the same whoever starts it. A driver: the use of its device, and never the driver's own authority.
- `/users/anna` and `drives` cannot be kept apart today, since `fs` answers every request of whoever can send to it. And `ACQUIRE_ANY`, which the shell holds, reaches every service, so an ordinary
  person's shell must not have it.
- A program holds at most 64 capabilities, so a long list of single things is given as a folder.

## What to build

1. Folder capabilities (`docs/filesystem-layout.md` 8), which change CLAUDE.md 7.10 and 13.6.
2. A login, and a session that is given one person's capabilities. A key for `remote` belongs to a person (`backlog/148`).
3. `users`, and the question at the first start.
