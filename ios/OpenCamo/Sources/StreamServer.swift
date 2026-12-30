import Darwin
import Foundation
import Network
import UIKit

/// Accumulates raw TCP byte chunks into complete 12-byte-header OCAM packets (exact proven pattern from ios-cam).
private final class OcamPacketAccumulator {
    private var buffer = Data()

    func reset() {
        buffer.removeAll(keepingCapacity: true)
    }

    func append(_ data: Data) -> [(UInt8, Data)] {
        buffer.append(data)
        var out: [(UInt8, Data)] = []

        while buffer.count >= 12 {
            let s = buffer.startIndex
            guard buffer[s] == OpenCamoProtocol.magic[0],
                  buffer[s + 1] == OpenCamoProtocol.magic[1],
                  buffer[s + 2] == OpenCamoProtocol.magic[2],
                  buffer[s + 3] == OpenCamoProtocol.magic[3] else {
                buffer.removeAll()
                break
            }

            let msgType = buffer[s + 4]
            let b8 = UInt32(buffer[s + 8])
            let b9 = UInt32(buffer[s + 9])
            let b10 = UInt32(buffer[s + 10])
            let b11 = UInt32(buffer[s + 11])
            let payloadLen = Int((b8 << 24) | (b9 << 16) | (b10 << 8) | b11)

            if payloadLen > 8 * 1024 * 1024 {
                buffer.removeAll()
                break
            }

            let totalSize = 12 + payloadLen
            if buffer.count < totalSize {
                break
            }

            let payload = buffer.subdata(in: (s + 12)..<(s + totalSize))
            buffer.removeSubrange(s..<(s + totalSize))
            out.append((msgType, payload))
        }
        return out
    }
}

final class StreamServer: ObservableObject {
    @Published var clientConnected = false
    @Published var connectionBadge = "LISTO"
    @Published var clientEndpointDescription = "Esperando PC (USB o Wi-Fi)"
    @Published var localIpAddress: String = "Sin Wi-Fi"
    @Published var listenStatus: String = "USB 54323 · Wi-Fi 54321"
    @Published var txMbps: Double = 0.0

    // 1) Proven NWListener for Wi-Fi LAN (triggers iOS Local Network permission & NECP access)
    private var nwListener: NWListener?
    private var activeNwConn: NWConnection?
    private let nwQueue = DispatchQueue(label: "io.opencamo.nw", qos: .userInteractive)
    private let nwAccumulator = OcamPacketAccumulator()

    // 2) Dedicated 127.0.0.1 Loopback POSIX server for USB usbmuxd
    private var usbServerFd: Int32 = -1
    private var activeUsbFd: Int32 = -1
    private let usbAcceptQueue = DispatchQueue(label: "io.opencamo.usb.accept", qos: .userInteractive)
    private let usbSendQueue = DispatchQueue(label: "io.opencamo.usb.send", qos: .userInteractive)
    private let usbReadQueue = DispatchQueue(label: "io.opencamo.usb.read", qos: .userInteractive)

    // Shared transport state & strict 1-frame backpressure (zero latency buildup!)
    private let stateLock = NSLock()
    private var nwReady = false
    private var inFlightFrames = 0
    private let maxInFlightFrames = 1
    private var isRunning = false

    private var txBytesWindow = 0
    private var txWindowStart = CFAbsoluteTimeGetCurrent()
    private var beaconTimer: DispatchSourceTimer?
    private var telemetryTimer: DispatchSourceTimer?
    private var udpSocket: Int32 = -1

    weak var cameraManager: CameraManager?

    /// Fast non-blocking check so VideoToolbox only encodes when a PC client is ready!
    var canAcceptVideoFrame: Bool {
        stateLock.lock()
        let hasClient = nwReady || (activeUsbFd >= 0)
        let ok = hasClient && (inFlightFrames < maxInFlightFrames)
        stateLock.unlock()
        return ok
    }

    func start(cameraManager: CameraManager) {
        self.cameraManager = cameraManager
        self.isRunning = true
        updateLocalIP()

        cameraManager.shouldEncodeFrame = { [weak self] in
            self?.canAcceptVideoFrame ?? false
        }
        cameraManager.encoder.onEncodedPacket = { [weak self] codec, isKeyframe, ptsMicros, annexB in
            self?.broadcastVideoPacket(codec: codec, isKeyframe: isKeyframe, ptsMicros: ptsMicros, annexB: annexB)
        }

        startWifiNWListener()
        startUsbLoopbackServer()
        startUDPBroadcast()
        startTelemetryLoop()
    }

    func stop() {
        isRunning = false
        beaconTimer?.cancel()
        telemetryTimer?.cancel()
        beaconTimer = nil
        telemetryTimer = nil
        if udpSocket >= 0 {
            Darwin.close(udpSocket)
            udpSocket = -1
        }

        stateLock.lock()
        nwReady = false
        inFlightFrames = 0
        let ufd = activeUsbFd
        activeUsbFd = -1
        let sfd = usbServerFd
        usbServerFd = -1
        stateLock.unlock()

        if ufd >= 0 {
            Darwin.shutdown(ufd, SHUT_RDWR)
            Darwin.close(ufd)
        }
        if sfd >= 0 {
            Darwin.shutdown(sfd, SHUT_RDWR)
            Darwin.close(sfd)
        }

        activeNwConn?.cancel()
        activeNwConn = nil
        nwListener?.cancel()
        nwListener = nil
    }

    // MARK: - 1) Proven Wi-Fi NWListener (Port 54321, identical to working ios-cam)
    private func startWifiNWListener() {
        do {
            let params = NWParameters.tcp
            params.allowLocalEndpointReuse = true
            if let tcpOpts = params.defaultProtocolStack.transportProtocol as? NWProtocolTCP.Options {
                tcpOpts.noDelay = true
            }
            guard let port = NWEndpoint.Port(rawValue: OpenCamoProtocol.defaultTcpPort) else { return }
            let listener = try NWListener(using: params, on: port)

            listener.stateUpdateHandler = { [weak self] state in
                if case .failed(let err) = state {
                    DispatchQueue.main.async {
                        self?.listenStatus = "Error Wi-Fi: \(err.localizedDescription)"
                    }
                }
            }

            listener.newConnectionHandler = { [weak self] newConn in
                self?.acceptNwConnection(newConn)
            }

            listener.start(queue: nwQueue)
            self.nwListener = listener
        } catch {
            DispatchQueue.main.async {
                self.listenStatus = "Error TCP: \(error.localizedDescription)"
            }
        }
    }

    private func acceptNwConnection(_ conn: NWConnection) {
        // Disconnect any previous client cleanly
        closeUsbClient(expectedFd: nil)
        activeNwConn?.cancel()
        nwAccumulator.reset()
        activeNwConn = conn

        stateLock.lock()
        nwReady = false
        inFlightFrames = 0
        stateLock.unlock()

        conn.stateUpdateHandler = { [weak self] state in
            guard let self = self else { return }
            switch state {
            case .ready:
                self.stateLock.lock()
                self.nwReady = true
                self.inFlightFrames = 0
                self.stateLock.unlock()

                let desc = "\(conn.endpoint)"
                let isLoop = desc.contains("127.0.0.1") || desc.contains("::1")
                DispatchQueue.main.async {
                    self.clientConnected = true
                    self.connectionBadge = isLoop ? "USB EN VIVO" : "WI-FI EN VIVO"
                    self.clientEndpointDescription = isLoop ? "Conectado por Cable USB" : "Conectado · Wi-Fi PC"
                }
                self.cameraManager?.encoder.requestKeyframe()
                self.sendTelemetryNow(includeLenses: true)
                self.nwReceiveLoop(conn)

            case .failed, .cancelled:
                if self.activeNwConn === conn {
                    self.stateLock.lock()
                    self.nwReady = false
                    self.inFlightFrames = 0
                    let stillHasUsb = (self.activeUsbFd >= 0)
                    self.stateLock.unlock()

                    if !stillHasUsb {
                        DispatchQueue.main.async {
                            self.clientConnected = false
                            self.connectionBadge = "LISTO"
                            self.clientEndpointDescription = "Esperando PC (USB o Wi-Fi)"
                            self.txMbps = 0.0
                        }
                    }
                }
            default:
                break
            }
        }
        conn.start(queue: nwQueue)
    }

    private func nwReceiveLoop(_ conn: NWConnection) {
        conn.receive(minimumIncompleteLength: 1, maximumLength: 65536) { [weak self] data, _, isComplete, error in
            guard let self = self else { return }
            if let data = data, !data.isEmpty {
                let packets = self.nwAccumulator.append(data)
                for (msgType, payload) in packets {
                    self.handleMessage(typeRaw: msgType, payload: payload, replyViaNw: conn, replyViaUsbFd: -1)
                }
            }
            if isComplete || error != nil {
                conn.cancel()
                return
            }
            self.nwReceiveLoop(conn)
        }
    }

    // MARK: - 2) Dedicated 127.0.0.1 Loopback POSIX Server for USB usbmuxd (Port 54323)
    private func startUsbLoopbackServer() {
        let fd = Darwin.socket(AF_INET, SOCK_STREAM, IPPROTO_TCP)
        guard fd >= 0 else { return }

        var yes: Int32 = 1
        Darwin.setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &yes, socklen_t(MemoryLayout<Int32>.size))
        Darwin.setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &yes, socklen_t(MemoryLayout<Int32>.size))

        var addr = sockaddr_in()
        addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        addr.sin_family = sa_family_t(AF_INET)
        addr.sin_port = OpenCamoProtocol.usbLoopbackPort.bigEndian
        // Bind strictly to 127.0.0.1 (INADDR_LOOPBACK) — always allowed by iOS sandbox for usbmuxd!
        addr.sin_addr.s_addr = UInt32(0x7F00_0001).bigEndian

        let bindRes = withUnsafePointer(to: &addr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sa in
                Darwin.bind(fd, sa, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
        guard bindRes == 0 && Darwin.listen(fd, 4) == 0 else {
            Darwin.close(fd)
            return
        }

        stateLock.lock()
        usbServerFd = fd
        stateLock.unlock()

        usbAcceptQueue.async { [weak self] in
            self?.usbAcceptLoop(listenFd: fd)
        }
    }

    private func usbAcceptLoop(listenFd: Int32) {
        while isRunning {
            var clientAddr = sockaddr_in()
            var clientLen = socklen_t(MemoryLayout<sockaddr_in>.size)
            let cfd = withUnsafeMutablePointer(to: &clientAddr) { ptr in
                ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sa in
                    Darwin.accept(listenFd, sa, &clientLen)
                }
            }
            if cfd < 0 {
                if !isRunning { break }
                if errno == EINTR { continue }
                usleep(50_000)
                continue
            }

            var yes: Int32 = 1
            Darwin.setsockopt(cfd, IPPROTO_TCP, TCP_NODELAY, &yes, socklen_t(MemoryLayout<Int32>.size))
            Darwin.setsockopt(cfd, SOL_SOCKET, SO_NOSIGPIPE, &yes, socklen_t(MemoryLayout<Int32>.size))
            var sndBuf: Int32 = 384 * 1024
            Darwin.setsockopt(cfd, SOL_SOCKET, SO_SNDBUF, &sndBuf, socklen_t(MemoryLayout<Int32>.size))

            // Switch active client to this USB connection
            activeNwConn?.cancel()
            activeNwConn = nil
            closeUsbClient(expectedFd: nil)

            stateLock.lock()
            nwReady = false
            activeUsbFd = cfd
            inFlightFrames = 0
            stateLock.unlock()

            DispatchQueue.main.async {
                self.clientConnected = true
                self.connectionBadge = "USB EN VIVO"
                self.clientEndpointDescription = "Conectado por Cable USB (0 lag)"
            }

            cameraManager?.encoder.requestKeyframe()
            sendTelemetryNow(includeLenses: true)

            usbReadQueue.async { [weak self] in
                self?.usbClientReadLoop(fd: cfd)
            }
        }
    }

    private func usbClientReadLoop(fd: Int32) {
        let acc = OcamPacketAccumulator()
        var buf = [UInt8](repeating: 0, count: 16384)
        while isRunning {
            let n = buf.withUnsafeMutableBytes { raw -> Int in
                guard let base = raw.baseAddress else { return -1 }
                return Darwin.recv(fd, base, 16384, 0)
            }
            if n > 0 {
                let packets = acc.append(Data(buf[0..<n]))
                for (msgType, payload) in packets {
                    handleMessage(typeRaw: msgType, payload: payload, replyViaNw: nil, replyViaUsbFd: fd)
                }
            } else if n < 0 && errno == EINTR {
                continue
            } else {
                break
            }
        }
        closeUsbClient(expectedFd: fd)
    }

    private func closeUsbClient(expectedFd: Int32?) {
        stateLock.lock()
        let fd = activeUsbFd
        if fd < 0 || (expectedFd != nil && expectedFd != fd) {
            stateLock.unlock()
            return
        }
        activeUsbFd = -1
        inFlightFrames = 0
        let stillHasNw = nwReady
        stateLock.unlock()

        Darwin.shutdown(fd, SHUT_RDWR)
        Darwin.close(fd)

        if !stillHasNw {
            DispatchQueue.main.async {
                self.clientConnected = false
                self.connectionBadge = "LISTO"
                self.clientEndpointDescription = "Esperando PC (USB o Wi-Fi)"
                self.txMbps = 0.0
            }
        }
    }

    // MARK: - Unified Send & Control Dispatch
    private func handleMessage(typeRaw: UInt8, payload: Data, replyViaNw: NWConnection?, replyViaUsbFd: Int32) {
        guard let type = OpenCamoProtocol.MessageType(rawValue: typeRaw) else { return }
        switch type {
        case .control:
            if let cmd = try? JSONDecoder().decode(CameraControlCommand.self, from: payload) {
                cameraManager?.applyControlCommand(cmd)
            }
        case .pingPong:
            let pong = OpenCamoProtocol.encodePacket(type: .pingPong, payload: payload)
            if let conn = replyViaNw {
                nwQueue.async {
                    conn.send(content: pong, completion: .contentProcessed { _ in })
                }
            } else if replyViaUsbFd >= 0 {
                usbSendQueue.async { [weak self] in
                    if !sendAllPosix(fd: replyViaUsbFd, data: pong) {
                        self?.closeUsbClient(expectedFd: replyViaUsbFd)
                    }
                }
            }
        default:
            break
        }
    }

    private func broadcastVideoPacket(codec: VideoCodecType, isKeyframe: Bool, ptsMicros: UInt64, annexB: Data) {
        stateLock.lock()
        let useNw = nwReady
        let ufd = activeUsbFd
        if !useNw && ufd < 0 {
            stateLock.unlock()
            return
        }
        if inFlightFrames >= maxInFlightFrames && !isKeyframe {
            stateLock.unlock()
            return
        }
        inFlightFrames += 1
        stateLock.unlock()

        let packet = OpenCamoProtocol.encodeVideoPacket(
            codec: codec,
            isKeyframe: isKeyframe,
            ptsMicros: ptsMicros,
            annexB: annexB
        )
        recordTxBytes(packet.count)

        if useNw {
            nwQueue.async { [weak self] in
                guard let self = self, let conn = self.activeNwConn, self.isNwReadyLocked() else {
                    self?.decrementInFlight()
                    return
                }
                conn.send(content: packet, completion: .contentProcessed { [weak self] _ in
                    self?.decrementInFlight()
                })
            }
        } else if ufd >= 0 {
            usbSendQueue.async { [weak self] in
                guard let self = self else { return }
                defer { self.decrementInFlight() }
                if !sendAllPosix(fd: ufd, data: packet) {
                    self.closeUsbClient(expectedFd: ufd)
                }
            }
        } else {
            decrementInFlight()
        }
    }

    private func isNwReadyLocked() -> Bool {
        stateLock.lock()
        let r = nwReady
        stateLock.unlock()
        return r
    }

    private func decrementInFlight() {
        stateLock.lock()
        inFlightFrames = max(0, inFlightFrames - 1)
        stateLock.unlock()
    }

    private func recordTxBytes(_ count: Int) {
        txBytesWindow += count
        let now = CFAbsoluteTimeGetCurrent()
        let elapsed = now - txWindowStart
        if elapsed >= 1.0 {
            let mbps = (Double(txBytesWindow) * 8.0) / (elapsed * 1_000_000.0)
            txBytesWindow = 0
            txWindowStart = now
            DispatchQueue.main.async {
                self.txMbps = mbps
            }
        }
    }

    // MARK: - Telemetry (Lightweight 5s delta, full lenses only on connect!) & UDP Discovery
    private func startTelemetryLoop() {
        let timer = DispatchSource.makeTimerSource(queue: nwQueue)
        timer.schedule(deadline: .now() + 3.0, repeating: 5.0)
        timer.setEventHandler { [weak self] in
            self?.sendTelemetryNow(includeLenses: false)
        }
        timer.resume()
        telemetryTimer = timer
    }

    private func sendTelemetryNow(includeLenses: Bool) {
        guard let cam = cameraManager else { return }
        stateLock.lock()
        let useNw = nwReady
        let ufd = activeUsbFd
        stateLock.unlock()
        if !useNw && ufd < 0 { return }

        let tel = cam.buildTelemetry(includeLenses: includeLenses)
        guard let json = try? JSONEncoder().encode(tel) else { return }
        let pkt = OpenCamoProtocol.encodePacket(type: .telemetry, payload: json)

        if useNw {
            nwQueue.async { [weak self] in
                guard let self = self, let conn = self.activeNwConn, self.isNwReadyLocked() else { return }
                conn.send(content: pkt, completion: .contentProcessed { _ in })
            }
        } else if ufd >= 0 {
            usbSendQueue.async { [weak self] in
                if !sendAllPosix(fd: ufd, data: pkt) {
                    self?.closeUsbClient(expectedFd: ufd)
                }
            }
        }
    }

    private func startUDPBroadcast() {
        let fd = Darwin.socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP)
        guard fd >= 0 else { return }
        var yes: Int32 = 1
        Darwin.setsockopt(fd, SOL_SOCKET, SO_BROADCAST, &yes, socklen_t(MemoryLayout<Int32>.size))
        udpSocket = fd

        let timer = DispatchSource.makeTimerSource(queue: nwQueue)
        timer.schedule(deadline: .now(), repeating: .seconds(2))
        timer.setEventHandler { [weak self] in
            self?.sendBeacon()
        }
        timer.resume()
        beaconTimer = timer
    }

    private func sendBeacon() {
        guard udpSocket >= 0 else { return }
        // CRITICAL: Never emit 255.255.255.255 broadcast or query getifaddrs while actively streaming!
        // 802.11 broadcast frames force Wi-Fi radios down to 1-6 Mbps legacy rates, causing periodic stutters.
        stateLock.lock()
        let busyStreaming = nwReady || (activeUsbFd >= 0)
        stateLock.unlock()
        if busyStreaming {
            return
        }

        updateLocalIP()
        let beacon = DiscoveryBeacon(
            app: "OpenCamo",
            version: 1,
            device_name: UIDevice.current.name,
            model: UIDevice.current.model,
            port: OpenCamoProtocol.defaultTcpPort
        )
        guard let data = try? JSONEncoder().encode(beacon) else { return }

        var addr = sockaddr_in()
        addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        addr.sin_family = sa_family_t(AF_INET)
        addr.sin_port = OpenCamoProtocol.defaultDiscoveryPort.bigEndian
        addr.sin_addr.s_addr = in_addr_t(0xFFFF_FFFF)

        data.withUnsafeBytes { rawBuf in
            guard let base = rawBuf.baseAddress else { return }
            withUnsafePointer(to: &addr) { ptr in
                ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sa in
                    _ = Darwin.sendto(udpSocket, base, data.count, 0, sa, socklen_t(MemoryLayout<sockaddr_in>.size))
                }
            }
        }
    }

    private func updateLocalIP() {
        var found = "Sin Wi-Fi"
        var fallback: String?
        var ifaddr: UnsafeMutablePointer<ifaddrs>?
        if getifaddrs(&ifaddr) == 0 {
            var ptr = ifaddr
            while ptr != nil {
                defer { ptr = ptr?.pointee.ifa_next }
                guard let iface = ptr?.pointee, let addr = iface.ifa_addr else { continue }
                if addr.pointee.sa_family == UInt8(AF_INET) {
                    let name = String(cString: iface.ifa_name)
                    var host = [CChar](repeating: 0, count: Int(NI_MAXHOST))
                    if getnameinfo(addr, socklen_t(addr.pointee.sa_len), &host, socklen_t(host.count), nil, 0, NI_NUMERICHOST) == 0 {
                        let ip = String(cString: host)
                        if name == "en0" {
                            found = ip
                            break
                        } else if name.hasPrefix("bridge") || name.hasPrefix("en") {
                            fallback = ip
                        }
                    }
                }
            }
            freeifaddrs(ifaddr)
        }
        if found == "Sin Wi-Fi", let fb = fallback {
            found = fb
        }
        DispatchQueue.main.async {
            if self.localIpAddress != found {
                self.localIpAddress = found
            }
        }
    }
}

private func sendAllPosix(fd: Int32, data: Data) -> Bool {
    var sent = 0
    let total = data.count
    while sent < total {
        let n = data.withUnsafeBytes { raw -> Int in
            guard let base = raw.baseAddress else { return -1 }
            return Darwin.send(fd, base.advanced(by: sent), total - sent, 0)
        }
        if n > 0 {
            sent += n
        } else if n < 0 && errno == EINTR {
            continue
        } else {
            return false
        }
    }
    return true
}
