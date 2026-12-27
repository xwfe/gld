//! Linux / Android `/proc` 纯文本解析与进程树 BFS 收集（无系统调用，可在任意宿主单测）。

use std::collections::{HashMap, HashSet, VecDeque};

/// 从 `/proc/<pid>/stat` 解析进程状态字符（如 `'R'`/`'S'`/`'Z'`）与父进程 PID（`ppid`）。
///
/// `comm` 字段包在括号里且自身可能包含空格与嵌套括号（例如 `1234 (node (worker) 2) S 999 ...`），
/// 因此必须从最后一个 `')'` 往后切分字段。
#[cfg_attr(
    not(any(target_os = "linux", target_os = "android", test)),
    allow(dead_code)
)]
pub(super) fn parse_proc_stat(stat: &str) -> Option<(char, u32)> {
    let (state, ppid, _) = parse_proc_stat_ids(stat)?;
    Some((state, ppid))
}

/// 从 `/proc/<pid>/stat` 同时解析状态字符、父进程 PID（`ppid`）与进程组 ID（`pgrp`）。
#[cfg_attr(
    not(any(target_os = "linux", target_os = "android", test)),
    allow(dead_code)
)]
pub(super) fn parse_proc_stat_ids(stat: &str) -> Option<(char, u32, u32)> {
    let end = stat.rfind(')')?;
    let rest = stat.get(end + 2..)?;
    let mut fields = rest.split_whitespace();
    let state = fields.next()?.chars().next()?;
    let ppid = fields.next()?.parse::<u32>().ok()?;
    let pgrp = fields.next()?.parse::<u32>().ok().unwrap_or(0);
    Some((state, ppid, pgrp))
}

/// 根据快照中的 `(pid, ppid)` 对，从 `root_pid` 出发做广度优先遍历，返回自顶向下的全部后代 PID。
///
/// 相比单趟线性扫描 `/proc` 目录项，先建邻接表再 BFS 能正确处理 PID 回绕后“子 PID < 父 PID”的情形，
/// 并用 `seen` 集合天然防环；调用方反向遍历即可按“先孙后子”顺序发送终止信号。
pub(super) fn descendants_bfs(root_pid: u32, pairs: &[(u32, u32)]) -> Vec<u32> {
    let mut children_by_parent: HashMap<u32, Vec<u32>> = HashMap::new();
    for &(pid, ppid) in pairs {
        if pid != ppid {
            children_by_parent.entry(ppid).or_default().push(pid);
        }
    }
    let mut seen = HashSet::from([root_pid]);
    let mut queue = VecDeque::from([root_pid]);
    let mut ordered = Vec::new();
    while let Some(current) = queue.pop_front() {
        if let Some(children) = children_by_parent.get(&current) {
            for &child in children {
                if seen.insert(child) {
                    ordered.push(child);
                    queue.push_back(child);
                }
            }
        }
    }
    ordered
}

/// 从 `/proc/net/tcp` 或 `/proc/net/tcp6` 文本中提取处于 `LISTEN`（`0A`）状态且本地端口等于 `port` 的 socket inode。
#[cfg_attr(
    not(any(target_os = "linux", target_os = "android", test)),
    allow(dead_code)
)]
pub(super) fn listening_inodes_for_port(proc_net_tcp: &str, port: u16) -> Vec<String> {
    let port_hex = format!("{port:04X}");
    let mut inodes = Vec::new();
    for line in proc_net_tcp.lines().skip(1) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 10 {
            continue;
        }
        let local = parts[1];
        let state = parts[3];
        if state != "0A" {
            continue;
        }
        let Some((_, port_part)) = local.split_once(':') else {
            continue;
        };
        if port_part.eq_ignore_ascii_case(&port_hex) {
            let inode = parts[9];
            if inode != "0" && !inodes.iter().any(|existing| existing == inode) {
                inodes.push(inode.to_string());
            }
        }
    }
    inodes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_proc_stat_handles_spaces_and_nested_parentheses_in_comm() {
        let stat = "4242 (node (worker) 2) S 3100 2999 2999 0 -1 4194304 120 0 0 0 1 0 0 0 20 0 1 0 12345 1048576 256";
        assert_eq!(parse_proc_stat(stat), Some(('S', 3100)));
        assert_eq!(parse_proc_stat_ids(stat), Some(('S', 3100, 2999)));

        let zombie =
            "9001 (defunct-child) Z 4242 4242 4242 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 20000 0 0";
        assert_eq!(parse_proc_stat(zombie), Some(('Z', 4242)));
    }

    #[test]
    fn descendants_bfs_collects_wrapped_lower_pids_and_breaks_cycles() {
        // 模拟 PID 回绕：root=30000 -> child=120 -> grandchild=45，外加无关环 7<->8
        let pairs = vec![(45, 120), (120, 30000), (500, 1), (7, 8), (8, 7)];
        let ordered = descendants_bfs(30000, &pairs);
        assert_eq!(ordered, vec![120, 45]);
    }

    #[test]
    fn listening_inodes_match_ipv4_and_ipv6_listen_sockets_only() {
        let tcp = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 123456 1 0000000000000000 100 0 0 10 0
   1: 0100007F:1F90 0100007F:C350 01 00000000:00000000 00:00000000 00000000  1000        0 999999 1 0000000000000000 20 4 30 10 -1";
        let tcp6 = "\
  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000000000000000000000000000:1F90 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 654321 1 0000000000000000 100 0 0 10 0";

        assert_eq!(listening_inodes_for_port(tcp, 8080), vec!["123456"]);
        assert_eq!(listening_inodes_for_port(tcp6, 8080), vec!["654321"]);
        assert!(listening_inodes_for_port(tcp, 9000).is_empty());
    }
}
