import Foundation

enum OpenCamoProtocol {
    static let magic: [UInt8] = [0x4F, 0x43, 0x41, 0x4D] // "OCAM"
    static let defaultTcpPort: UInt16 = 54321
    static let defaultDiscoveryPort: UInt16 = 54322
    static let usbLoopbackPort: UInt16 = 54323

    enum MessageType: UInt8 {
        case video = 0x01
        case control = 0x02
        case telemetry = 0x03
        case audio = 0x04
        case pingPong = 0x05
    }

    static func encodePacket(type: MessageType, payload: Data) -> Data {
        var packet = Data(capacity: 12 + payload.count)
        packet.append(contentsOf: magic)
        packet.append(type.rawValue)
        packet.append(contentsOf: [0, 0, 0])
        var lenBE = UInt32(payload.count).bigEndian
        withUnsafeBytes(of: &lenBE) { packet.append(contentsOf: $0) }
        packet.append(payload)
        return packet
    }

    static func encodeVideoPacket(
        codec: VideoCodecType,
        isKeyframe: Bool,
        ptsMicros: UInt64,
        annexB: Data
    ) -> Data {
        var payload = Data(capacity: 10 + annexB.count)
        payload.append(codec == .hevc ? 1 : 0)
        payload.append(isKeyframe ? 1 : 0)
        var ptsBE = ptsMicros.bigEndian
        withUnsafeBytes(of: &ptsBE) { payload.append(contentsOf: $0) }
        payload.append(annexB)
        return encodePacket(type: .video, payload: payload)
    }
}

enum VideoCodecType: String, Codable {
    case h264
    case hevc
}

struct CameraControlCommand: Codable {
    var lens_id: String?
    var width: Int?
    var height: Int?
    var fps: Int?
    var bitrate_mbps: Int?
    var codec: VideoCodecType?
    var hdr_10bit: Bool?
    var zoom: Float?
    var focus_mode: String?
    var focus_position: Float?
    var exposure_mode: String?
    var iso: Float?
    var shutter_denominator: Float?
    var exposure_bias: Float?
    var wb_mode: String?
    var wb_temperature: Float?
    var wb_tint: Float?
    var torch_level: Float?
    var stabilization: String?
    var orientation: String?
    var dim_screen: Bool?
    var request_keyframe: Bool?
}

struct LensInfo: Codable {
    var id: String
    var name: String
    var position: String
    var min_zoom: Float
    var max_zoom: Float
    var min_iso: Float
    var max_iso: Float
    var min_shutter_denom: Float
    var max_shutter_denom: Float
    var has_torch: Bool
}

struct DeviceTelemetry: Codable {
    var device_name: String
    var model: String
    var ios_version: String
    var battery_level: Float
    var battery_charging: Bool
    var thermal_state: String
    var active_lens_id: String
    var width: Int
    var height: Int
    var fps: Int
    var actual_fps: Float
    var bitrate_mbps: Float
    var codec: VideoCodecType
    var hdr_10bit: Bool
    var zoom: Float
    var focus_mode: String
    var focus_position: Float
    var exposure_mode: String
    var iso: Float
    var shutter_denominator: Float
    var exposure_bias: Float
    var wb_mode: String
    var wb_temperature: Float
    var wb_tint: Float
    var torch_level: Float
    var stabilization: String
    var orientation: String
    var dim_screen: Bool
    var lenses: [LensInfo]
}

struct DiscoveryBeacon: Codable {
    var app: String
    var version: Int
    var device_name: String
    var model: String
    var port: UInt16
}
