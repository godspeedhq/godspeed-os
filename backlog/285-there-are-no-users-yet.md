# 285. There are no users yet: a person is a folder and a set of capabilities

**Status: OPEN.** 2027-01-01. The design is `docs/filesystem-layout.md` 8 and 9, and until now had no entry here. Nothing of it is built but the folders.

A formatted drive has `/users/default` for the one person there is. The shell starts there, and anyone at the machine can do everything.

## What is decided

- **No administrator.** A user is a set of capabilities handed out at login. Somebody who looks after the machine was given more of them, and no name confers anything.
- **Folder capabilities come first.** Any program that can reach `fs` can read every file today, so a folder for each person would be separate in name only.
- **`os install` asks nothing about users** (`backlog/150`). Until there is a login, a name would promise a protection that is not there. With one, the first start asks who the machine is for,
  since whoever installs it may not be who uses it, and renames the one folder. So no account is left over.
- **That first person is given everything the machine can hand out**, since somebody has to be able to give it to others. Other people's files are not in it.
- **The prompt does not name the person**: it is `gsh>` at the machine. Logged in from another machine it begins with this one's name, `t630 gsh>`, so that a command is not given to the wrong one.
  Not `t630@gsh>`: what is before an `@` is a person, and after it a place. So a machine needs a name, which is asked for at the first start.
- **The words are `grant` and `revoke`**, and `users caps` lists everything that can be granted and who has it, so nobody has to remember it.
- **No user is on a machine unless somebody there made it.** A name that is on every machine is one that can be attacked everywhere.
- **Groups**, made by the people of the machine; none comes with the system. A group is not somebody: it has no password and cannot log in. There are no groups inside groups, since that is where
  nobody can tell any more who can do what.
- **Nobody is ever anyone but themselves.** There is no command to become somebody else, since the record would then name the wrong person. Who needs help shows it at their own screen, and the
  helper logs in beside the locked session and grants what is missing.
- **A person's files are theirs.** Nobody else can open them unless their owner grants it, whoever looks after the machine included, who can see how much there is, and erase it. Anyone can grant what is
  theirs, and that does not need `users`.
- **There are two ways round that, and neither is silent:** the code of a reset password, and adding a removed person again. Both are in the record.
- **The record cannot be changed or erased by anyone**, `everything` included, and is kept over a restart.
- **The folder stays `/users/default`** until there is a name for it (2027-01-01).

## The rules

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

## The login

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
- `logout` ends the session and stops what that person left running. `lock` keeps it, and asks for the password again. Somebody else can log in beside a locked session.
- Over `remote` the key says who it is, and there is no password.
- A password is not kept: what is kept is what Argon2id makes of it, with a salt of its own and the settings used, in `/system/services/login/`, and only once folder capabilities keep every other program out of there.
- It protects a running machine. Somebody with the drive in their hands can read it, until drives are encrypted.

## What can be granted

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
users password                            users remove ben from family
users reset password for ben              users lock ben
users history [ben]                       users unlock ben
users caps [ben | family]
users grant <capability> to <ben | family> [readonly | readwrite | writeonly] [for 1 hour]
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
- `users remove ben` keeps the files and says where they are, and nobody can open them. `users remove ben delete files` erases `/users/ben` too, after a question that says how much is there. Files
  of theirs in other places stay. Adding a person of that name again asks whether the earlier one's files are for this one, who may be somebody else. Without that, the name is taken until they are erased.
- `users lock ben` logs them out at once and lets them in no more, over `remote` either. Files and capabilities are kept. Nobody can lock themselves, or the last one who has `users`.
- `users reset password for ben` gives a code that works once, and a new password has to be chosen with it. The old one stops working. Not `users reset ben`, since `drives reset` erases.
- `users password` changes one's own, and asks for the old one.

**The record**, `users history`:

- It is the login's own file on the drive, and not `events`, which is in memory on purpose and gone after a restart. The line is written before the thing is done; if it cannot be, it is not done.
- In it: logins, wrong passwords, grants, revokes, locks, resets, and people and groups added or removed. Not other commands, and never what was typed. A name that nobody has is recorded as *unknown name*, as it
  may have been a password.
- Everyone sees the lines about themselves, and who did it. Whoever has `users` sees all of them. Nobody is told that there are lines they do not see.
- Erasing the whole drive erases it too. A copy sent to another machine could come later.

**Seen when this was gone through as a whole, and to settle while it is built:**

- **`packages`, `drives` and `services` are as good as `everything`.** Today a package that may use `fs` can read every file, `drives` can erase everybody's, and the login is a service too. So they are warned
  about as `users` is, `services` does not reach the login, and no grant to a package may reach a person's folder but by that person.
- **The record has to have an end.** Its size is fixed, and wrong passwords one after another are one line with a count, or anybody could push the rest out by typing nonsense.
- **What was shared with somebody cannot be passed on by them**, or taking it back would not take it back.
- **`for 1 hour` is counted by the machine's own count and not the clock**, which can be set, and a restart ends it. A Pi has no clock until the network gives it one, so a line may have no time.
- **The test suites and the boards over a serial cable** meet the login too. Serial is at the machine, so it asks as the screen does, and only a machine with no password goes straight to `gsh>`.
- **Who forgets the password of the only one with `users`** has the install stick, at the machine. It writes a line as well.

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
