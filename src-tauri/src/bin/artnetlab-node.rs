use std::{
    env,
    io::ErrorKind,
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket as StdUdp},
    process::ExitCode,
    time::{Duration, Instant},
};

use tokio::net::UdpSocket;

const ARTNET_ID: &[u8; 8] = b"Art-Net\0";
const OP_POLL: u16 = 0x2000;
const OP_POLL_REPLY: u16 = 0x2100;
const OP_DMX: u16 = 0x5000;
const OP_TOD_REQUEST: u16 = 0x8000;
const OP_TOD_DATA: u16 = 0x8100;
const OP_TOD_CONTROL: u16 = 0x8200;
const OP_RDM: u16 = 0x8300;
const UID: [u8; 6] = [0x41, 0x4c, 0x00, 0x00, 0x00, 0x01];
const BROADCAST_UID: [u8; 6] = [0xff; 6];

struct Opts {
    bind: Ipv4Addr,
    port: u16,
    dmx_to: Ipv4Addr,
    hz: u32,
    net: u8,
    subnet: u8,
    universe: u8,
    channels: usize,
}

fn usage() -> &'static str {
    "\
artnetlab-node — local Art-Net node for Monitor, Record/Play, Discover, and RDM

  --bind <ipv4>       address announced to Discover (default: LAN address, else 127.0.0.1)
  --port <u16>        Art-Net port (default 6454)
  --dmx-to <ipv4>     where the chase is sent (default 255.255.255.255)
  --hz <1-44>         chase rate (default 30)
  --net <0-127>       Art-Net net (default 0)
  --subnet <0-15>     Art-Net subnet (default 0)
  --universe <0-15>   Art-Net universe (default 0)
  --channels <1-512>  chase width (default 16)
"
}

fn local_ipv4() -> Option<Ipv4Addr> {
    let sock = StdUdp::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    match sock.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_unspecified() && !ip.is_loopback() => Some(ip),
        _ => None,
    }
}

fn take_arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

fn parse_opts() -> Result<Opts, String> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{}", usage());
        std::process::exit(0);
    }
    let bind = match take_arg(&args, "--bind") {
        Some(v) => v
            .parse::<Ipv4Addr>()
            .map_err(|_| format!("invalid --bind {v}"))?,
        None => local_ipv4().unwrap_or(Ipv4Addr::LOCALHOST),
    };
    let port = match take_arg(&args, "--port") {
        Some(v) => v.parse::<u16>().map_err(|_| format!("invalid --port {v}"))?,
        None => 6454,
    };
    let dmx_to = match take_arg(&args, "--dmx-to") {
        Some(v) => v
            .parse::<Ipv4Addr>()
            .map_err(|_| format!("invalid --dmx-to {v}"))?,
        None => Ipv4Addr::BROADCAST,
    };
    let hz = match take_arg(&args, "--hz") {
        Some(v) => v
            .parse::<u32>()
            .map_err(|_| format!("invalid --hz {v}"))?
            .clamp(1, 44),
        None => 30,
    };
    let net = match take_arg(&args, "--net") {
        Some(v) => v
            .parse::<u8>()
            .map_err(|_| format!("invalid --net {v}"))?
            & 0x7f,
        None => 0,
    };
    let subnet = match take_arg(&args, "--subnet") {
        Some(v) => v
            .parse::<u8>()
            .map_err(|_| format!("invalid --subnet {v}"))?
            & 0x0f,
        None => 0,
    };
    let universe = match take_arg(&args, "--universe") {
        Some(v) => v
            .parse::<u8>()
            .map_err(|_| format!("invalid --universe {v}"))?
            & 0x0f,
        None => 0,
    };
    let channels = match take_arg(&args, "--channels") {
        Some(v) => v
            .parse::<usize>()
            .map_err(|_| format!("invalid --channels {v}"))?
            .clamp(1, 512),
        None => 16,
    };
    Ok(Opts {
        bind,
        port,
        dmx_to,
        hz,
        net,
        subnet,
        universe,
        channels,
    })
}

fn bind_socket(ip: Ipv4Addr, port: u16) -> std::io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    socket.set_broadcast(true)?;
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        let fd = socket.as_raw_fd();
        unsafe {
            let optval: libc::c_int = 1;
            let _ = libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_REUSEPORT,
                &optval as *const _ as *const libc::c_void,
                std::mem::size_of_val(&optval) as libc::socklen_t,
            );
        }
    }
    let addr = SocketAddr::from((ip, port));
    socket.bind(&addr.into())?;
    socket.set_nonblocking(true)?;
    let std_sock: StdUdp = socket.into();
    UdpSocket::from_std(std_sock)
}

fn put_cstr(dst: &mut [u8], text: &str) {
    let bytes = text.as_bytes();
    let n = bytes.len().min(dst.len().saturating_sub(1));
    dst[..n].copy_from_slice(&bytes[..n]);
}

fn poll_reply(ip: Ipv4Addr, port: u16) -> Vec<u8> {
    let mut pkt = vec![0u8; 239];
    pkt[..8].copy_from_slice(ARTNET_ID);
    pkt[8..10].copy_from_slice(&OP_POLL_REPLY.to_le_bytes());
    pkt[10..14].copy_from_slice(&ip.octets());
    pkt[14..16].copy_from_slice(&port.to_le_bytes());
    pkt[17] = 14;
    pkt[20] = 0x00;
    pkt[21] = 0xff;
    pkt[24] = 0x4c;
    pkt[25] = 0x41;
    put_cstr(&mut pkt[26..44], "Lab Node");
    put_cstr(&mut pkt[44..108], "ArtNetLab test node");
    put_cstr(&mut pkt[108..172], "#0001 [0001] OK");
    pkt[173] = 1;
    pkt[174] = 0x80;
    pkt[190] = 0;
    pkt[200] = 0x00;
    pkt[201..207].copy_from_slice(&[0x02, 0x00, 0x00, 0x00, 0x00, 0x01]);
    pkt[207..211].copy_from_slice(&ip.octets());
    pkt[211] = 1;
    pkt
}

fn art_dmx(net: u8, subnet: u8, universe: u8, sequence: u8, values: &[u8; 512]) -> Vec<u8> {
    let mut pkt = Vec::with_capacity(530);
    pkt.extend_from_slice(ARTNET_ID);
    pkt.extend_from_slice(&OP_DMX.to_le_bytes());
    pkt.extend_from_slice(&14u16.to_be_bytes());
    pkt.push(sequence);
    pkt.push(0);
    pkt.push(((subnet & 0x0f) << 4) | (universe & 0x0f));
    pkt.push(net & 0x7f);
    pkt.extend_from_slice(&512u16.to_be_bytes());
    pkt.extend_from_slice(values);
    pkt
}

fn fill_chase(values: &mut [u8; 512], phase: u32, channels: usize) {
    values.fill(0);
    values[0] = (phase & 0xff) as u8;
    values[1] = 255 - values[0];
    let width = channels.max(1);
    let head = (phase as usize / 4) % width;
    for i in 0..width {
        let dist = i.abs_diff(head);
        values[i] = values[i].max(255u16.saturating_sub(dist as u16 * 28) as u8);
    }
}

fn art_tod(net: u8, subuni: u8) -> Vec<u8> {
    let mut pkt = vec![0u8; 34];
    pkt[..8].copy_from_slice(ARTNET_ID);
    pkt[8..10].copy_from_slice(&OP_TOD_DATA.to_le_bytes());
    pkt[10..12].copy_from_slice(&14u16.to_be_bytes());
    pkt[12] = 1;
    pkt[13] = 1;
    pkt[20] = 1;
    pkt[21] = net & 0x7f;
    pkt[23] = subuni;
    pkt[25] = 1;
    pkt[27] = 1;
    pkt[28..34].copy_from_slice(&UID);
    pkt
}

fn rdm_checksum(body: &[u8]) -> u16 {
    let sum: u16 = body.iter().map(|&b| b as u16).sum();
    (!sum).wrapping_add(1)
}

fn rdm_message(
    dest: &[u8; 6],
    tn: u8,
    port_id: u8,
    class: u8,
    pid: u16,
    param: &[u8],
) -> Vec<u8> {
    let pdl = param.len().min(231) as u8;
    let msg_len = 20 + pdl as usize;
    let mut pkt = Vec::with_capacity(3 + msg_len + 2);
    pkt.push(0xcc);
    pkt.push(0x01);
    pkt.push(msg_len as u8);
    pkt.extend_from_slice(dest);
    pkt.extend_from_slice(&UID);
    pkt.push(tn);
    pkt.push(port_id);
    pkt.push(0);
    pkt.push(0);
    pkt.push(class);
    pkt.extend_from_slice(&pid.to_be_bytes());
    pkt.push(pdl);
    pkt.extend_from_slice(&param[..pdl as usize]);
    let cs = rdm_checksum(&pkt);
    pkt.extend_from_slice(&cs.to_be_bytes());
    pkt
}

fn art_rdm(net: u8, address: u8, rdm: &[u8]) -> Vec<u8> {
    let mut pkt = Vec::with_capacity(24 + rdm.len());
    pkt.extend_from_slice(ARTNET_ID);
    pkt.extend_from_slice(&OP_RDM.to_le_bytes());
    pkt.extend_from_slice(&14u16.to_be_bytes());
    pkt.push(1);
    pkt.push(0);
    pkt.extend_from_slice(&[0u8; 7]);
    pkt.push(net & 0x7f);
    pkt.push(0);
    pkt.push(address);
    pkt.extend_from_slice(rdm);
    pkt
}

fn device_info(dmx_address: u16) -> [u8; 19] {
    let mut param = [0u8; 19];
    param[0] = 0x01;
    param[3] = 0x01;
    param[4] = 0x01;
    param[5] = 0x01;
    param[9] = 0x01;
    param[11] = 0x04;
    param[13] = 0x01;
    param[14..16].copy_from_slice(&dmx_address.to_be_bytes());
    param
}

fn response_class(class: u8) -> Option<u8> {
    match class {
        0x10 => Some(0x11),
        0x20 => Some(0x21),
        0x30 => Some(0x31),
        _ => None,
    }
}

fn rdm_start(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|w| w == [0xcc, 0x01])
}

struct Node {
    net: u8,
    dmx_address: u16,
    identify: bool,
    last_rdm: Option<Vec<u8>>,
}

fn handle_rdm(node: &mut Node, buf: &[u8]) -> Option<Vec<u8>> {
    if buf.len() < 24 {
        return None;
    }
    let command = buf[22];
    let address = buf[23];
    if command == 0x02 {
        return node.last_rdm.clone();
    }
    let start = rdm_start(buf)?;
    let rdm = &buf[start..];
    if rdm.len() < 24 || rdm[0] != 0xcc || rdm[1] != 0x01 {
        return None;
    }
    let mut dest = [0u8; 6];
    dest.copy_from_slice(&rdm[3..9]);
    if dest != UID && dest != BROADCAST_UID {
        return None;
    }
    let mut ctrl = [0u8; 6];
    ctrl.copy_from_slice(&rdm[9..15]);
    let tn = rdm[15];
    let port_id = rdm[16];
    let class = rdm[19];
    let pid = u16::from_be_bytes([rdm[20], rdm[21]]);
    let pdl = rdm[22] as usize;
    if rdm.len() < 23 + pdl {
        return None;
    }
    let param = &rdm[23..23 + pdl];
    let reply_class = response_class(class)?;
    let reply_param: Vec<u8> = match (class, pid) {
        (0x10, 0x0001 | 0x0002) => Vec::new(),
        (0x20, 0x0060) => device_info(node.dmx_address).to_vec(),
        (0x20, 0x00f0) => node.dmx_address.to_be_bytes().to_vec(),
        (0x30, 0x00f0) if param.len() >= 2 => {
            let next = u16::from_be_bytes([param[0], param[1]]);
            if (1..=512).contains(&next) {
                node.dmx_address = next;
                println!("rdm address {next}");
            }
            Vec::new()
        }
        (0x30, 0x1000) => {
            node.identify = param.first().copied().unwrap_or(0) != 0;
            println!(
                "rdm identify {}",
                if node.identify { "on" } else { "off" }
            );
            Vec::new()
        }
        _ => return None,
    };
    let msg = rdm_message(&ctrl, tn, port_id, reply_class, pid, &reply_param);
    let pkt = art_rdm(node.net, address, &msg);
    node.last_rdm = Some(pkt.clone());
    Some(pkt)
}

fn opcode(buf: &[u8]) -> Option<u16> {
    if buf.len() < 10 || &buf[..8] != ARTNET_ID {
        return None;
    }
    Some(u16::from_le_bytes([buf[8], buf[9]]))
}

fn describe_dmx(buf: &[u8]) -> Option<String> {
    if buf.len() < 20 || opcode(buf) != Some(OP_DMX) {
        return None;
    }
    let len = u16::from_be_bytes([buf[16], buf[17]]) as usize;
    let data = &buf[18..18 + len.min(buf.len() - 18)];
    let a = data.first().copied().unwrap_or(0);
    let b = data.get(1).copied().unwrap_or(0);
    Some(format!("dmx ch1={a} ch2={b} len={len}"))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let opts = match parse_opts() {
        Ok(opts) => opts,
        Err(err) => {
            eprintln!("{err}\n{}", usage());
            return ExitCode::from(1);
        }
    };
    let sock = match bind_socket(Ipv4Addr::UNSPECIFIED, opts.port) {
        Ok(sock) => sock,
        Err(err) => {
            eprintln!("bind 0.0.0.0:{} failed: {err}", opts.port);
            return ExitCode::from(1);
        }
    };
    let lan_sock = if opts.bind != Ipv4Addr::LOCALHOST && !opts.bind.is_unspecified() {
        bind_socket(opts.bind, opts.port).ok()
    } else {
        None
    };
    let lo_sock = bind_socket(Ipv4Addr::LOCALHOST, opts.port).ok();
    let dmx_dest = SocketAddr::from((opts.dmx_to, opts.port));
    println!("ArtNetLab node");
    println!("  listen 0.0.0.0:{} as {}", opts.port, opts.bind);
    println!(
        "  dmx -> {dmx_dest}  net {} subnet {} universe {}  {} Hz  {} ch",
        opts.net, opts.subnet, opts.universe, opts.hz, opts.channels
    );
    println!("  rdm uid 414c:00000001  address 1");
    println!("Discover answers ArtPoll on the LAN broadcast.");
    println!("RDM uses Sender target {} or 127.0.0.1.", opts.bind);
    println!("Monitor and Record: the chase is sent to {dmx_dest}.");
    println!("Playback: point Play at {} and watch this terminal.", opts.bind);

    let mut node = Node {
        net: opts.net,
        dmx_address: 1,
        identify: false,
        last_rdm: None,
    };
    let mut phase: u32 = 0;
    let mut sequence: u8 = 1;
    let mut values = [0u8; 512];
    let mut buf = [0u8; 1200];
    let mut tick = tokio::time::interval(Duration::from_secs_f64(1.0 / opts.hz as f64));
    let mut last_dmx_log = Instant::now() - Duration::from_secs(1);
    let subuni = ((opts.subnet & 0x0f) << 4) | (opts.universe & 0x0f);
    let mut buf_lan = [0u8; 1200];
    let mut buf_lo = [0u8; 1200];

    loop {
        tokio::select! {
            _ = tick.tick() => {
                fill_chase(&mut values, phase, opts.channels);
                phase = phase.wrapping_add(1);
                sequence = sequence.wrapping_add(1);
                let pkt = art_dmx(opts.net, opts.subnet, opts.universe, sequence, &values);
                if let Err(err) = sock.send_to(&pkt, dmx_dest).await {
                    if err.kind() != ErrorKind::ConnectionRefused {
                        eprintln!("dmx send: {err}");
                    }
                }
            }
            received = sock.recv_from(&mut buf) => {
                dispatch(&sock, &mut node, &buf, received, opts.bind, opts.port, subuni, &mut last_dmx_log).await;
            }
            received = recv_ready(&lan_sock, &mut buf_lan) => {
                if let Some(sock_ref) = lan_sock.as_ref() {
                    dispatch(sock_ref, &mut node, &buf_lan, received, opts.bind, opts.port, subuni, &mut last_dmx_log).await;
                }
            }
            received = recv_ready(&lo_sock, &mut buf_lo) => {
                if let Some(sock_ref) = lo_sock.as_ref() {
                    dispatch(sock_ref, &mut node, &buf_lo, received, opts.bind, opts.port, subuni, &mut last_dmx_log).await;
                }
            }
        }
    }
}

async fn recv_ready(
    sock: &Option<UdpSocket>,
    buf: &mut [u8],
) -> std::io::Result<(usize, SocketAddr)> {
    match sock {
        Some(sock) => sock.recv_from(buf).await,
        None => std::future::pending().await,
    }
}

async fn dispatch(
    sock: &UdpSocket,
    node: &mut Node,
    buf: &[u8],
    received: std::io::Result<(usize, SocketAddr)>,
    advertise: Ipv4Addr,
    port: u16,
    subuni: u8,
    last_dmx_log: &mut Instant,
) {
    let (n, src) = match received {
        Ok(v) => v,
        Err(err) if err.kind() == ErrorKind::ConnectionRefused => return,
        Err(err) => {
            eprintln!("recv: {err}");
            return;
        }
    };
    let packet = &buf[..n];
    let Some(op) = opcode(packet) else { return };
    let own = src.port() == port
        && matches!(src.ip(), IpAddr::V4(ip) if ip.is_loopback() || ip == advertise);
    match op {
        OP_POLL => {
            let reply = poll_reply(advertise, port);
            let _ = sock.send_to(&reply, src).await;
            println!("poll from {src}");
        }
        OP_TOD_REQUEST | OP_TOD_CONTROL => {
            let reply = art_tod(node.net, subuni);
            let _ = sock.send_to(&reply, src).await;
            println!("tod from {src}");
        }
        OP_RDM => {
            if let Some(reply) = handle_rdm(node, packet) {
                let _ = sock.send_to(&reply, src).await;
            }
        }
        OP_DMX if !own => {
            if last_dmx_log.elapsed() >= Duration::from_millis(250) {
                if let Some(line) = describe_dmx(packet) {
                    println!("{line} from {src}");
                    *last_dmx_log = Instant::now();
                }
            }
        }
        _ => {}
    }
}
