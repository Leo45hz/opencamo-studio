import Darwin
import Foundation
import Network
import UIKit

final class StreamServer: ObservableObject {
    @Published var clientConnected = false
    @Published var clientEndpointDescription = "Esperando PC (USB o Wi-Fi)…"
    @Published var localIpAddress: String = "0.0.0.0"

    private let queue = DispatchQueue(label: "io.opencamo.network", qos: .userInteractive)
    private var listener: NWListener?
    private var activeConnection: NWConnection?
    private var isSendingVideo = false
    private var beaconTimer: DispatchSourceTimer?
    private var telemetryTimer: DispatchSourceTimer?

    weak var cameraManager: CameraManager?

    func start(cameraManager: CameraManager) {
        self.cameraManager = cameraManager
        self.localIpAddress = getLocalWiFiIPAddress() ?? "Sin Wi-Fi"

        cameraManager.encoder.onEncodedPacket = { [weak self] codec, isKeyframe, ptsMicros, annexB in
            self?.sendVideoPacket(codec: codec, isKeyframe: isKeyframe, ptsMicros: ptsMicros, annexB: annexB)
        }

        startTcpListener()
        startDiscoveryBeacon()
        startTelemetryLoop()
    }

    func stop() {
        beaconTimer?.cancel()
        telemetryTimer?.cancel()
        activeConnection?.cancel()
        listener?.cancel()
        activeConnection = nil
        listener = nil
    }

    private func startTcpListener() {
        let params = NWParameters.tcp
        params.allowLocalEndpointReuse = true
        if let tcpOpts = params.defaultProtocolStack.transportProtocol as? NWProtocolTCP.Options {
            tcpOpts.noDelay = true
        }

        guard let port = NWEndpoint.Port(rawValue: OpenCamoProtocol.defaultTcpPort),
              let listener = try? NWListener(using: params, on: port) else {
            print("[OpenCamo] Failed to create NWListener")
            return
        }

        listener.newConnectionHandler = { [weak self] conn in
            self?.handleNewConnection(conn)
        }
        listener.start(queue: queue)
        self.listener = listener
    }

    private func handleNewConnection(_ conn: NWConnection) {
        activeConnection?.cancel()
        activeConnection = conn
        isSendingVideo = false

        conn.stateUpdateHandler = { [weak self] state in
            guard let self = self else { return }
            switch state {
            case .ready:
                let desc = "\(conn.endpoint)"
                DispatchQueue.main.async {
                    self.clientConnected = true
                    self.clientEndpointDescription = "Conectado · \(desc)"
                }
                self.cameraManager?.encoder.requestKeyframe()
                self.sendTelemetryNow()
                self.receiveNextHeader(on: conn)
            case .failed, .cancelled:
                if self.activeConnection === conn {
                    self.activeConnection = nil
                    DispatchQueue.main.async {
                        self.clientConnected = false
                        self.clientEndpointDescription = "Esperando PC (USB o Wi-Fi)…"
                    }
                }
            default:
                break
            }
        }
        conn.start(queue: queue)
    }

    private func receiveNextHeader(on conn: NWConnection) {
        conn.receive(minimumIncompleteLength: 12, maximumLength: 12) { [weak self] data, _, isComplete, error in
            guard let self = self else { return }
            if let error = error {
                print("[OpenCamo] Header read error: \(error)")
                conn.cancel()
                return
            }
            guard let header = data, header.count == 12 else {
                if isComplete { conn.cancel() }
                return
            }

            let bytes = [UInt8](header)
            guard bytes[0] == OpenCamoProtocol.magic[0],
                  bytes[1] == OpenCamoProtocol.magic[1],
                  bytes[2] == OpenCamoProtocol.magic[2],
                  bytes[3] == OpenCamoProtocol.magic[3] else {
                conn.cancel()
                return
            }

            let msgType = bytes[4]
            let payloadLen = Int(UInt32(bytes[8]) << 24 | UInt32(bytes[9]) << 16 | UInt32(bytes[10]) << 8 | UInt32(bytes[11]))

            if payloadLen == 0 {
                self.receiveNextHeader(on: conn)
                return
            }
            if payloadLen > 4 * 1024 * 1024 {
                conn.cancel()
                return
            }

            conn.receive(minimumIncompleteLength: payloadLen, maximumLength: payloadLen) { [weak self] payloadData, _, _, err in
                guard let self = self else { return }
                if err != nil {
                    conn.cancel()
                    return
                }
                if let payload = payloadData {
                    self.handleIncomingMessage(typeRaw: msgType, payload: payload, on: conn)
                }
                self.receiveNextHeader(on: conn)
            }
        }
    }

    private func handleIncomingMessage(typeRaw: UInt8, payload: Data, on conn: NWConnection) {
        guard let type = OpenCamoProtocol.MessageType(rawValue: typeRaw) else { return }
        switch type {
        case .control:
            if let cmd = try? JSONDecoder().decode(CameraControlCommand.self, from: payload) {
                cameraManager?.applyControlCommand(cmd)
            }
        case .pingPong:
            // Echo back immediately so PC computes live RTT
            let pong = OpenCamoProtocol.encodePacket(type: .pingPong, payload: payload)
            conn.send(content: pong, completion: .contentProcessed { _ in })
        default:
            break
        }
    }

    private func sendVideoPacket(codec: VideoCodecType, isKeyframe: Bool, ptsMicros: UInt64, annexB: Data) {
        queue.async { [weak self] in
            guard let self = self, let conn = self.activeConnection else { return }
            // Drop non-keyframes if TCP send buffer is still busy so latency stays ultra-low
            if self.isSendingVideo && !isKeyframe {
                return
            }
            self.isSendingVideo = true
            let packet = OpenCamoProtocol.encodeVideoPacket(
                codec: codec,
                isKeyframe: isKeyframe,
                ptsMicros: ptsMicros,
                annexB: annexB
            )
            conn.send(content: packet, completion: .contentProcessed { [weak self] err in
                self?.isSendingVideo = false
                if err != nil {
                    conn.cancel()
                }
            })
        }
    }

    private func startTelemetryLoop() {
        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.schedule(deadline: .now() + 1.0, repeating: 1.5)
        timer.setEventHandler { [weak self] in
            self?.sendTelemetryNow()
        }
        timer.resume()
        telemetryTimer = timer
    }

    private func sendTelemetryNow() {
        guard let conn = activeConnection, let cam = cameraManager else { return }
        let tel = cam.buildTelemetry()
        guard let json = try? JSONEncoder().encode(tel) else { return }
        let pkt = OpenCamoProtocol.encodePacket(type: .telemetry, payload: json)
        conn.send(content: pkt, completion: .contentProcessed { _ in })
    }

    private func startDiscoveryBeacon() {
        let timer = DispatchSource.makeTimerSource(queue: queue)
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
}

private func broadcastUdp(data: Data, port: UInt16) {
    let fd = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP)
    guard fd >= 0 else { return }
    defer { close(fd) }

    var broadcastEnable: Int32 = 1
    setsockopt(fd, SOL_SOCKET, SO_BROADCAST, &broadcastEnable, socklen_t(MemoryLayout<Int32>.size))

    var addr = sockaddr_in()
    addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
    addr.sin_family = sa_family_t(AF_INET)
    addr.sin_port = port.bigEndian
    addr.sin_addr.s_addr = in_addr_t(0xFFFF_FFFF)

    data.withUnsafeBytes { rawBuf in
        guard let base = rawBuf.baseAddress else { return }
        withUnsafePointer(to: &addr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sockPtr in
                _ = sendto(fd, base, data.count, 0, sockPtr, socklen_t(MemoryLayout<sockaddr_in>.size))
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
