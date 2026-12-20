/-
  Tests: the root. Each file checks that the theorems are about states the kernel reaches, and that each
  invariant rules something out.
-/
import Tests.Capabilities
import Tests.IPC
import Tests.Reply
import Tests.Join
import Tests.Provenance
import Tests.ProvenanceRun
import Tests.Once
import Tests.Memory
import Tests.Sched
import Tests.Irq
import Tests.Flight
import Tests.Wake
import Tests.Mailbox
import Tests.ReplyTag
import Tests.JoinReply
import Tests.JoinReplyCap
import Tests.JoinReplyAwait
import Tests.JoinIrqOwn
import Tests.KillAct
import Tests.JoinSchedAct
import Tests.JoinIrq
import Tests.JoinSched
import Tests.JoinMem
import Tests.Handshake
import Tests.JoinAll
import Tests.JoinBlock
import Tests.JoinMemAct
import Tests.JoinIrqLife
import Tests.JoinHandshake
import Tests.Sender
import Tests.Grants
import Tests.Peers
import Tests.Owner
