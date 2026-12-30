#!/usr/bin/env python3
"""Runs a program under Android's rule for apps: the system calls below end it with SIGSYS instead of answering "unknown".
The list is what an arm64 app may not call on Android 10, worked out from bionic's SYSCALLS.TXT and SECCOMP_*.TXT
(tag android-10.0.0_r1), without those that no arm64 program has. 11 to 14 refuse the same or fewer. Usage: like_android.py PROGRAM ARGS..."""
import ctypes, os, re, struct, sys
REFUSED = """accept acct add_key adjtimex bpf cachestat chroot clock_adjtime clock_settime clone3 close_range delete_module epoll_pwait2 faccessat2
fanotify_init fanotify_mark fchmodat2 finit_module fsconfig fsmount fsopen fspick futex_requeue futex_wait futex_waitv futex_wake get_mempolicy get_robust_list
init_module io_pgetevents io_uring_enter io_uring_register io_uring_setup kcmp kexec_file_load kexec_load keyctl landlock_add_rule landlock_create_ruleset
landlock_restrict_self listmount lookup_dcookie lsm_get_self_attr lsm_list_modules lsm_set_self_attr map_shadow_stack mbind memfd_secret migrate_pages mount
mount_setattr move_mount move_pages mq_getsetattr mq_notify mq_open mq_timedreceive mq_timedsend mq_unlink msgctl msgget msgrcv msgsnd name_to_handle_at
open_by_handle_at open_tree openat2 pidfd_getfd pidfd_open pidfd_send_signal pkey_alloc pkey_free pkey_mprotect process_madvise process_mrelease quotactl_fd reboot
remap_file_pages request_key rseq semctl semget semop semtimedop set_mempolicy set_mempolicy_home_node set_robust_list setdomainname setfsgid setfsuid setgid
setgroups sethostname setregid setresgid setreuid settimeofday setuid shmat shmctl shmdt shmget statmount statx swapoff swapon syslog umount2 userfaultfd vhangup""".split()
assert os.uname().machine == 'x86_64', 'only written for x86-64'
numbers = {m[1]: int(m[2]) for m in re.finditer(r'#define __NR_(\w+)\s+(\d+)', open('/usr/include/x86_64-linux-gnu/asm/unistd_64.h').read())}
nr = sorted(numbers[c] for c in REFUSED if c in numbers)
ins = lambda code, jt, jf, k: struct.pack('<HBBI', code, jt, jf, k)
prog = ins(0x20, 0, 0, 0)
for i, n in enumerate(nr): prog += ins(0x15, len(nr) - i, 0, n)
prog += ins(0x06, 0, 0, 0x7fff0000) + ins(0x06, 0, 0, 0x00030000)  # allow, or trap
class Prog(ctypes.Structure): _fields_ = [('len', ctypes.c_ushort), ('filter', ctypes.c_char_p)]
libc = ctypes.CDLL(None, use_errno=True)
for a in ((38, 1, 0, 0, 0), (22, 2, ctypes.byref(Prog(len(prog) // 8, prog)), 0, 0)):  # no new privileges, then the filter
    if libc.prctl(*a): sys.exit('this system has no seccomp: ' + os.strerror(ctypes.get_errno()))
os.execv(sys.argv[1], sys.argv[1:])
