import Darwin
import Foundation
import UIKit

final class StreamServer: ObservableObject {
    @Published var clientConnected = false
    @Published var connectionBadge = "LISTO"
    @Published var clientEndpointDescription = "Esperando PC (USB o Wi-Fi)"
    @Published var localIpAddress: String = "Sin Wi-Fi"
    @Published var listenStatus: String = "Iniciando…"
    @Published var txMbps: Double = 0.0

    private let acceptQueue = DispatchQueue(label: "io.opencamo.tcp.accept", qos: .userInteractive)
    private let sendQueue = DispatchQueue(label: "io.opencamo.tcp.send", qos: .userInteractive)
    private let readQueue = DispatchQueue(label: "io.opencamo.tcp.read", qos: .userInteractive)
    private let timerQueue = DispatchQueue(label: "io.opencamo.timers", qos: .utility)

    private var serverFd: Int32 = -1
    private var activeFd: Int32 = -1
    private let fdLock = NSLock()
    private var isRunning = false
    private var pendingVideoFrames = 0

    // Live TX bitrate meter
    private var txBytesWindow = 0
    private var txWindowStart = CFAbsoluteTimeGetCurrent()

    private var beaconTimer: DispatchSourceTimer?
    private var telemetryTimer: DispatchSourceTimer?

    weak var cameraManager: CameraManager?

    func start(cameraManager: CameraManager) {
        self.cameraManager = cameraManager
        self.localIpAddress = getLocalWiFiIPAddress() ?? "Sin Wi-Fi"
        self.isRunning = true

        cameraManager.encoder.onEncodedPacket = { [weak self] codec, isKeyframe, ptsMicros, annexB in
            self?.enqueueVideoPacket(codec: codec, isKeyframe: isKeyframe, ptsMicros: ptsMicros, annexB: annexB)
        }

        startDualStackTcpServer()
        startDiscoveryBeacon()
        startTelemetryLoop()
    }

    func stop() {
        isRunning = false
        beaconTimer?.cancel()
        telemetryTimer?.cancel()
        beaconTimer = nil
        telemetryTimer = nil

        closeActiveClient(expectedFd: nil)

        fdLock.lock()
        let sfd = serverFd
        serverFd = -1
        fdLock.unlock()
        if sfd >= 0 {
            Darwin.shutdown(sfd, SHUT_RDWR)
            Darwin.close(sfd)
        }
    }

    /// Creates a dual-stack IPv6+IPv4 TCP listening socket (accepts BOTH ::1 and 127.0.0.1 for usbmuxd + Wi-Fi).
    private func startDualStackTcpServer() {
        var listenFd: Int32 = -1

        // Prefer dual-stack AF_INET6 with IPV6_V6ONLY = 0
        let fd6 = Darwin.socket(AF_INET6, SOCK_STREAM, IPPROTO_TCP)
        if fd6 >= 0 {
            var yes: Int32 = 1
            var no: Int32 = 0
            Darwin.setsockopt(fd6, SOL_SOCKET, SO_REUSEADDR, &yes, socklen_t(MemoryLayout<Int32>.size))
            Darwin.setsockopt(fd6, SOL_SOCKET, SO_NOSIGPIPE, &yes, socklen_t(MemoryLayout<Int32>.size))
            Darwin.setsockopt(fd6, IPPROTO_IPV6, IPV6_V6ONLY, &no, socklen_t(MemoryLayout<Int32>.size))

            var addr6 = sockaddr_in6()
            addr6.sin6_len = UInt8(MemoryLayout<sockaddr_in6>.size)
            addr6.sin6_family = sa_family_t(AF_INET6)
            addr6.sin6_port = OpenCamoProtocol.defaultTcpPort.bigEndian
            addr6.sin6_addr = in6addr_any

            let bindRes = withUnsafePointer(to: &addr6) { ptr in
                ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sockPtr in
                    Darwin.bind(fd6, sockPtr, socklen_t(MemoryLayout<sockaddr_in6>.size))
                }
            }
            if bindRes == 0 && Darwin.listen(fd6, 4) == 0 {
                listenFd = fd6
            } else {
                Darwin.close(fd6)
            }
        }

        // Fallback to IPv4-only if dual-stack failed
        if listenFd < 0 {
            let fd4 = Darwin.socket(AF_INET, SOCK_STREAM, IPPROTO_TCP)
            guard fd4 >= 0 else { return }
            var yes: Int32 = 1
            Darwin.setsockopt(fd4, SOL_SOCKET, SO_REUSEADDR, &yes, socklen_t(MemoryLayout<Int32>.size))
            Darwin.setsockopt(fd4, SOL_SOCKET, SO_NOSIGPIPE, &yes, socklen_t(MemoryLayout<Int32>.size))

            var addr4 = sockaddr_in()
            addr4.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
            addr4.sin_family = sa_family_t(AF_INET)
            addr4.sin_port = OpenCamoProtocol.defaultTcpPort.bigEndian
            addr4.sin_addr.s_addr = in_addr_t(0)

            let bindRes = withUnsafePointer(to: &addr4) { ptr in
                ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sockPtr in
                    Darwin.bind(fd4, sockPtr, socklen_t(MemoryLayout<sockaddr_in>.size))
                }
            }
            guard bindRes == 0 && Darwin.listen(fd4, 4) == 0 else {
                let err = errno
                Darwin.close(fd4)
                DispatchQueue.main.async {
                    self.listenStatus = "Error puerto \(OpenCamoProtocol.defaultTcpPort) (\(err))"
                }
                return
            }
            listenFd = fd4
        }

        DispatchQueue.main.async {
            self.listenStatus = "Activo · Puerto \(OpenCamoProtocol.defaultTcpPort)"
        }

        fdLock.lock()
        serverFd = listenFd
        fdLock.unlock()

        acceptQueue.async { [weak self] in
            self?.acceptLoop(listenFd: listenFd)
        }
    }

    private func acceptLoop(listenFd: Int32) {
        while isRunning {
            var storage = sockaddr_storage()
            var clientLen = socklen_t(MemoryLayout<sockaddr_storage>.size)
            let clientFd = withUnsafeMutablePointer(to: &storage) { ptr in
                ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sockPtr in
                    Darwin.accept(listenFd, sockPtr, &clientLen)
                }
            }

            if clientFd < 0 {
                if !isRunning { break }
                if errno == EINTR { continue }
                usleep(50_000)
                continue
            }

            var yes: Int32 = 1
            Darwin.setsockopt(clientFd, IPPROTO_TCP, TCP_NODELAY, &yes, socklen_t(MemoryLayout<Int32>.size))
            Darwin.setsockopt(clientFd, SOL_SOCKET, SO_NOSIGPIPE, &yes, socklen_t(MemoryLayout<Int32>.size))
            var sndBuf: Int32 = 4 * 1024 * 1024
            Darwin.setsockopt(clientFd, SOL_SOCKET, SO_SNDBUF, &sndBuf, socklen_t(MemoryLayout<Int32>.size))

            closeActiveClient(expectedFd: nil)
            fdLock.lock()
            activeFd = clientFd
            pendingVideoFrames = 0
            fdLock.unlock()

            let peerIp = peerIpString(from: &storage)
            let isUsb = (peerIp == "127.0.0.1" || peerIp == "::1" || peerIp == "::ffff:127.0.0.1")
            let badge = isUsb ? "USB EN VIVO" : "WI-FI EN VIVO"
            let desc = isUsb ? "Conectado por Cable USB" : "Conectado por Wi-Fi (\(peerIp))"

            DispatchQueue.main.async {
                self.clientConnected = true
                self.connectionBadge = badge
                self.clientEndpointDescription = desc
            }

            cameraManager?.encoder.requestKeyframe()
            sendTelemetryNow()

            readQueue.async { [weak self] in
                self?.clientReadLoop(fd: clientFd)
            }
        }
    }

    private func clientReadLoop(fd: Int32) {
        var header = [UInt8](repeating: 0, count: 12)
        while isRunning {
            guard recvExact(fd: fd, buffer: &header, count: 12) else {
                break
            }

            guard header[0] == OpenCamoProtocol.magic[0],
                  header[1] == OpenCamoProtocol.magic[1],
                  header[2] == OpenCamoProtocol.magic[2],
                  header[3] == OpenCamoProtocol.magic[3] else {
                break
            }

            let msgType = header[4]
            let payloadLen = Int(
                UInt32(header[8]) << 24 |
                UInt32(header[9]) << 16 |
                UInt32(header[10]) << 8 |
                UInt32(header[11])
            )

            if payloadLen == 0 { continue }
            if payloadLen > 4 * 1024 * 1024 { break }

            var payloadBytes = [UInt8](repeating: 0, count: payloadLen)
            guard recvExact(fd: fd, buffer: &payloadBytes, count: payloadLen) else {
                break
            }

            handleIncomingMessage(typeRaw: msgType, payload: Data(payloadBytes), fd: fd)
        }

        closeActiveClient(expectedFd: fd)
    }

    private func handleIncomingMessage(typeRaw: UInt8, payload: Data, fd: Int32) {
        guard let type = OpenCamoProtocol.MessageType(rawValue: typeRaw) else { return }
        switch type {
        case .control:
            if let cmd = try? JSONDecoder().decode(CameraControlCommand.self, from: payload) {
                cameraManager?.applyControlCommand(cmd)
            }
        case .pingPong:
            let pong = OpenCamoProtocol.encodePacket(type: .pingPong, payload: payload)
            sendQueue.async { [weak self] in
                guard let self = self, self.currentActiveFd() == fd else { return }
                if !sendAll(fd: fd, data: pong) {
                    self.closeActiveClient(expectedFd: fd)
                }
            }
        default:
            break
        }
    }

    private func enqueueVideoPacket(codec: VideoCodecType, isKeyframe: Bool, ptsMicros: UInt64, annexB: Data) {
        fdLock.lock()
        let fd = activeFd
        if fd < 0 {
            fdLock.unlock()
            return
        }
        if pendingVideoFrames >= 2 && !isKeyframe {
            fdLock.unlock()
            return
        }
        pendingVideoFrames += 1
        fdLock.unlock()

        let packet = OpenCamoProtocol.encodeVideoPacket(
            codec: codec,
            isKeyframe: isKeyframe,
            ptsMicros: ptsMicros,
            annexB: annexB
        )

        sendQueue.async { [weak self] in
            guard let self = self else { return }
            defer {
                self.fdLock.lock()
                self.pendingVideoFrames = max(0, self.pendingVideoFrames - 1)
                self.fdLock.unlock()
            }
            guard self.currentActiveFd() == fd else { return }
            if !sendAll(fd: fd, data: packet) {
                self.closeActiveClient(expectedFd: fd)
                return
            }

            self.txBytesWindow += packet.count
            let now = CFAbsoluteTimeGetCurrent()
            let elapsed = now - self.txWindowStart
            if elapsed >= 1.0 {
                let mbps = (Double(self.txBytesWindow) * 8.0) / (elapsed * 1_000_000.0)
                self.txBytesWindow = 0
                self.txWindowStart = now
                DispatchQueue.main.async {
                    self.txMbps = mbps
                }
            }
        }
    }

    private func startTelemetryLoop() {
        let timer = DispatchSource.makeTimerSource(queue: timerQueue)
        timer.schedule(deadline: .now() + 1.0, repeating: 1.5)
        timer.setEventHandler { [weak self] in
            self?.sendTelemetryNow()
        }
        timer.resume()
        telemetryTimer = timer
    }

    private func sendTelemetryNow() {
        let fd = currentActiveFd()
        guard fd >= 0, let cam = cameraManager else { return }
        let tel = cam.buildTelemetry()
        guard let json = try? JSONEncoder().encode(tel) else { return }
        let pkt = OpenCamoProtocol.encodePacket(type: .telemetry, payload: json)
        sendQueue.async { [weak self] in
            guard let self = self, self.currentActiveFd() == fd else { return }
            if !sendAll(fd: fd, data: pkt) {
                self.closeActiveClient(expectedFd: fd)
            }
        }
    }

    private func startDiscoveryBeacon() {
        let timer = DispatchSource.makeTimerSource(queue: timerQueue)
        timer.schedule(deadline: .now() + 0.5, repeating: 2.0)
        timer.setEventHandler { [weak self] in
            guard let self = self else { return }
            let ip = getLocalWiFiIPAddress() ?? "Sin Wi-Fi"
            DispatchQueue.main.async { self.localIpAddress = ip }

            let beacon = DiscoveryBeacon(
                app: "OpenCamo",
                version: 1,
                device_name: UIDevice.current.name,
                model: UIDevice.current.model,
                port: OpenCamoProtocol.defaultTcpPort
            )
            if let data = try? JSONEncoder().encode(beacon) {
                broadcastUdp(data: data, port: OpenCamoProtocol.defaultDiscoveryPort)
            }
        }
        timer.resume()
        beaconTimer = timer
    }

    private func currentActiveFd() -> Int32 {
        fdLock.lock()
        let fd = activeFd
        fdLock.unlock()
        return fd
    }

    private func closeActiveClient(expectedFd: Int32?) {
        fdLock.lock()
        let fd = activeFd
        if fd < 0 {
            fdLock.unlock()
            return
        }
        if let exp = expectedFd, exp != fd {
            fdLock.unlock()
            return
        }
        activeFd = -1
        pendingVideoFrames = 0
        fdLock.unlock()

        Darwin.shutdown(fd, SHUT_RDWR)
        Darwin.close(fd)

        DispatchQueue.main.async {
            self.clientConnected = false
            self.connectionBadge = "LISTO"
            self.clientEndpointDescription = "Esperando PC (USB o Wi-Fi)"
            self.txMbps = 0.0
        }
    }
}

private func recvExact(fd: Int32, buffer: inout [UInt8], count: Int) -> Bool {
    var received = 0
    while received < count {
        let n = buffer.withUnsafeMutableBytes { rawBuf -> Int in
            guard let base = rawBuf.baseAddress else { return -1 }
            return Darwin.recv(fd, base.advanced(by: received), count - received, 0)
        }
        if n > 0 {
            received += n
        } else if n == 0 {
            return false
        } else {
            if errno == EINTR { continue }
            return false
        }
    }
    return true
}

private func sendAll(fd: Int32, data: Data) -> Bool {
    var sent = 0
    let total = data.count
    while sent < total {
        let n = data.withUnsafeBytes { rawBuf -> Int in
            guard let base = rawBuf.baseAddress else { return -1 }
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

private func peerIpString(from storage: inout sockaddr_storage) -> String {
    var hostBuf = [CChar](repeating: 0, count: Int(NI_MAXHOST))
    let len = socklen_t(storage.ss_len)
    let ok = withUnsafePointer(to: &storage) { ptr -> Int32 in
        ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sa in
            getnameinfo(sa, len, &hostBuf, socklen_t(hostBuf.count), nil, 0, NI_NUMERICHOST)
        }
    }
    return ok == 0 ? String(cString: hostBuf) : "0.0.0.0"
}

private func broadcastUdp(data: Data, port: UInt16) {
    let fd = Darwin.socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP)
    guard fd >= 0 else { return }
    defer { Darwin.close(fd) }

    var broadcastEnable: Int32 = 1
    Darwin.setsockopt(fd, SOL_SOCKET, SO_BROADCAST, &broadcastEnable, socklen_t(MemoryLayout<Int32>.size))

    var addr = sockaddr_in()
    addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
    addr.sin_family = sa_family_t(AF_INET)
    addr.sin_port = port.bigEndian
    addr.sin_addr.s_addr = in_addr_t(0xFFFF_FFFF)

    data.withUnsafeBytes { rawBuf in
        guard let base = rawBuf.baseAddress else { return }
        withUnsafePointer(to: &addr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sockPtr in
                _ = Darwin.sendto(fd, base, data.count, 0, sockPtr, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
    }
}

private func getLocalWiFiIPAddress() -> String? {
    var address: String?
    var ifaddr: UnsafeMutablePointer<ifaddrs>?
    guard getifaddrs(&ifaddr) == 0, let firstAddr = ifaddr else { return nil }
    defer { freeifaddrs(ifaddr) }

    var ptr = firstAddr
    while true {
        let flags = Int32(ptr.pointee.ifa_flags)
        let isUp = (flags & (IFF_UP | IFF_RUNNING)) == (IFF_UP | IFF_RUNNING)
        let isLoopback = (flags & IFF_LOOPBACK) != 0
        if isUp && !isLoopback, let sa = ptr.pointee.ifa_addr, sa.pointee.sa_family == UInt8(AF_INET) {
            let name = String(cString: ptr.pointee.ifa_name)
            var hostBuf = [CChar](repeating: 0, count: Int(NI_MAXHOST))
            if getnameinfo(sa, socklen_t(sa.pointee.sa_len), &hostBuf, socklen_t(hostBuf.count), nil, 0, NI_NUMERICHOST) == 0 {
                let ip = String(cString: hostBuf)
                if name == "en0" {
                    return ip
                }
                address = ip
            }
        }
        guard let next = ptr.pointee.ifa_next else { break }
        ptr = next
    }
    return address
}
