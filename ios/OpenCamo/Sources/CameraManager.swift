import AVFoundation
import CoreMedia
import Foundation
import UIKit

final class CameraManager: NSObject, ObservableObject, AVCaptureVideoDataOutputSampleBufferDelegate {
    let session = AVCaptureSession()
    private let sessionQueue = DispatchQueue(label: "io.opencamo.camera.session", qos: .userInteractive)
    private let sampleQueue = DispatchQueue(label: "io.opencamo.camera.sample", qos: .userInteractive)

    private var activeInput: AVCaptureDeviceInput?
    private let videoOutput = AVCaptureVideoDataOutput()
    private var deviceMap: [String: AVCaptureDevice] = [:]

    let encoder = HardwareEncoder()
    var shouldEncodeFrame: (() -> Bool)?

    // Published state for SwiftUI HUD
    @Published var isRunning = false
    @Published var activeLensId: String = "wide"
    @Published var resolutionLabel: String = "1920x1080"
    @Published var fps: Int = 60
    @Published var actualFps: Float = 0.0
    @Published var bitrateMbps: Int = 24
    @Published var codec: VideoCodecType = .h264
    @Published var hdr10Bit: Bool = false
    @Published var dimScreen: Bool = false
    @Published var torchOn: Bool = false
    @Published var availableLenses: [LensInfo] = []

    // Active settings mirror (owned exclusively by sessionQueue)
    private var currentLensId: String = "wide"
    private var targetWidth: Int = 1920
    private var targetHeight: Int = 1080
    private var targetFps: Int = 60
    private var targetBitrateMbps: Int = 24
    private var targetCodec: VideoCodecType = .h264
    private var targetHdr10Bit: Bool = false
    private var currentZoom: Float = 1.0
    private var focusMode: String = "auto"
    private var focusPosition: Float = 0.5
    private var exposureMode: String = "auto"
    private var iso: Float = 100.0
    private var shutterDenom: Float = 120.0
    private var exposureBias: Float = 0.0
    private var wbMode: String = "auto"
    private var wbTemp: Float = 5600.0
    private var wbTint: Float = 0.0
    private var torchLevel: Float = 0.0
    // Default stabilization OFF so iOS does NOT crop 20% of the sensor or add 3 frames of buffer!
    private var stabilization: String = "off"
    private var orientation: String = "landscape_right"

    // FPS tracking
    private var fpsFrameCount = 0
    private var fpsWindowStart = CFAbsoluteTimeGetCurrent()

    override init() {
        super.init()
        UIDevice.current.isBatteryMonitoringEnabled = true
    }

    func start() {
        AVCaptureDevice.requestAccess(for: .video) { [weak self] granted in
            guard granted, let self = self else { return }
            self.sessionQueue.async {
                self.discoverDevices()
                self.configureInitialSession()
            }
        }
    }

    func stop() {
        sessionQueue.async {
            if self.session.isRunning {
                self.session.stopRunning()
            }
            self.encoder.invalidate()
            DispatchQueue.main.async {
                self.isRunning = false
            }
        }
    }

    private func discoverDevices() {
        var found: [LensInfo] = []
        var map: [String: AVCaptureDevice] = [:]

        let backDiscovery = AVCaptureDevice.DiscoverySession(
            deviceTypes: [.builtInWideAngleCamera, .builtInUltraWideCamera, .builtInTelephotoCamera],
            mediaType: .video,
            position: .back
        )
        for dev in backDiscovery.devices {
            let (id, name): (String, String)
            switch dev.deviceType {
            case .builtInUltraWideCamera:
                id = "ultrawide"
                name = "Ultra Wide 0.5x"
            case .builtInTelephotoCamera:
                id = "telephoto"
                name = "Telephoto"
            default:
                id = "wide"
                name = "Wide 1x (Principal)"
            }
            map[id] = dev
            found.append(makeLensInfo(id: id, name: name, position: "back", dev: dev))
        }

        let frontDiscovery = AVCaptureDevice.DiscoverySession(
            deviceTypes: [.builtInWideAngleCamera],
            mediaType: .video,
            position: .front
        )
        if let front = frontDiscovery.devices.first {
            map["front"] = front
            found.append(makeLensInfo(id: "front", name: "Frontal TrueDepth", position: "front", dev: front))
        }

        self.deviceMap = map
        DispatchQueue.main.async {
            self.availableLenses = found
        }
    }

    private func makeLensInfo(id: String, name: String, position: String, dev: AVCaptureDevice) -> LensInfo {
        let fmt = dev.activeFormat
        let minShut = Float(1.0 / max(CMTimeGetSeconds(fmt.maxExposureDuration), 0.0001))
        let maxShut = Float(1.0 / max(CMTimeGetSeconds(fmt.minExposureDuration), 0.00005))
        return LensInfo(
            id: id,
            name: name,
            position: position,
            min_zoom: Float(dev.minAvailableVideoZoomFactor),
            max_zoom: min(Float(dev.maxAvailableVideoZoomFactor), 10.0),
            min_iso: fmt.minISO,
            max_iso: fmt.maxISO,
            min_shutter_denom: max(10.0, minShut),
            max_shutter_denom: min(8000.0, maxShut),
            has_torch: dev.hasTorch
        )
    }

    private func configureInitialSession() {
        session.beginConfiguration()
        session.sessionPreset = .inputPriority

        let startLens = deviceMap["wide"] != nil ? "wide" : (deviceMap.keys.first ?? "wide")
        guard let dev = deviceMap[startLens],
              let input = try? AVCaptureDeviceInput(device: dev),
              session.canAddInput(input) else {
            session.commitConfiguration()
            return
        }

        session.addInput(input)
        activeInput = input
        currentLensId = startLens

        videoOutput.alwaysDiscardsLateVideoFrames = true
        // Use standard Rec.709 VideoRange (420v) — prevents crushed blacks/washed contrast and matches VideoToolbox & FFmpeg natively!
        videoOutput.videoSettings = [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
        ]
        videoOutput.setSampleBufferDelegate(self, queue: sampleQueue)
        if session.canAddOutput(videoOutput) {
            session.addOutput(videoOutput)
        }

        applyFormatLocked(device: dev, width: targetWidth, height: targetHeight, fps: targetFps, hdr10Bit: targetHdr10Bit)
        applyConnectionSettingsLocked()
        session.commitConfiguration()

        encoder.configure(
            width: Int32(targetWidth),
            height: Int32(targetHeight),
            fps: targetFps,
            bitrateMbps: targetBitrateMbps,
            codec: targetCodec,
            hdr10Bit: targetHdr10Bit
        )

        session.startRunning()
        DispatchQueue.main.async {
            self.isRunning = true
            self.activeLensId = startLens
            self.resolutionLabel = "\(self.targetWidth)x\(self.targetHeight)"
        }
    }

    func switchLensLocal(_ lensId: String) {
        applyControlCommand(CameraControlCommand(lens_id: lensId))
    }

    func toggleTorchLocal() {
        let nextLevel: Float = torchOn ? 0.0 : 0.7
        torchOn = !torchOn
        applyControlCommand(CameraControlCommand(torch_level: nextLevel))
    }

    func flipFrontBackLocal() {
        let next = (activeLensId == "front") ? "wide" : "front"
        applyControlCommand(CameraControlCommand(lens_id: next))
    }

    func tapToFocus(normalizedPoint: CGPoint) {
        sessionQueue.async { [weak self] in
            guard let device = self?.activeInput?.device else { return }
            do {
                try device.lockForConfiguration()
                if device.isFocusPointOfInterestSupported {
                    device.focusPointOfInterest = normalizedPoint
                    if device.isFocusModeSupported(.autoFocus) {
                        device.focusMode = .autoFocus
                    }
                }
                if device.isExposurePointOfInterestSupported {
                    device.exposurePointOfInterest = normalizedPoint
                    if device.isExposureModeSupported(.continuousAutoExposure) {
                        device.exposureMode = .continuousAutoExposure
                    }
                }
                device.unlockForConfiguration()
            } catch {
                print("[OpenCamo] tapToFocus error: \(error)")
            }
        }
    }

    func applyControlCommand(_ cmd: CameraControlCommand) {
        sessionQueue.async { [weak self] in
            guard let self = self else { return }

            if let dim = cmd.dim_screen {
                DispatchQueue.main.async { self.dimScreen = dim }
            }

            var needsFormatReconfig = false
            var needsEncoderReconfig = false

            if let w = cmd.width, let h = cmd.height, (w != self.targetWidth || h != self.targetHeight) {
                self.targetWidth = w
                self.targetHeight = h
                needsFormatReconfig = true
                needsEncoderReconfig = true
            }
            if let f = cmd.fps, f != self.targetFps {
                self.targetFps = f
                needsFormatReconfig = true
                needsEncoderReconfig = true
            }
            if let c = cmd.codec, c != self.targetCodec {
                self.targetCodec = c
                needsEncoderReconfig = true
            }
            if let hdr = cmd.hdr_10bit, hdr != self.targetHdr10Bit {
                self.targetHdr10Bit = hdr
                needsFormatReconfig = true
                needsEncoderReconfig = true
            }
            if let mbps = cmd.bitrate_mbps, mbps != self.targetBitrateMbps {
                self.targetBitrateMbps = mbps
                if !needsEncoderReconfig {
                    self.encoder.updateBitrate(mbps: mbps)
                }
            }

            // Switch physical lens if requested
            if let newLens = cmd.lens_id, newLens != self.currentLensId, let newDev = self.deviceMap[newLens] {
                self.session.beginConfiguration()
                if let old = self.activeInput {
                    self.session.removeInput(old)
                }
                if let newInput = try? AVCaptureDeviceInput(device: newDev), self.session.canAddInput(newInput) {
                    self.session.addInput(newInput)
                    self.activeInput = newInput
                    self.currentLensId = newLens
                    needsFormatReconfig = true
                }
                self.session.commitConfiguration()
            }

            guard let device = self.activeInput?.device else { return }

            if needsFormatReconfig {
                self.session.beginConfiguration()
                let pixelFmt = self.targetHdr10Bit
                    ? kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange
                    : kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
                self.videoOutput.videoSettings = [
                    kCVPixelBufferPixelFormatTypeKey as String: pixelFmt
                ]
                self.applyFormatLocked(
                    device: device,
                    width: self.targetWidth,
                    height: self.targetHeight,
                    fps: self.targetFps,
                    hdr10Bit: self.targetHdr10Bit
                )
                self.applyConnectionSettingsLocked()
                self.session.commitConfiguration()
            }

            if let orient = cmd.orientation {
                self.orientation = orient
                self.applyConnectionSettingsLocked()
            }
            if let stab = cmd.stabilization {
                self.stabilization = stab
                self.applyConnectionSettingsLocked()
            }

            // Apply live sensor controls
            do {
                try device.lockForConfiguration()

                if let z = cmd.zoom {
                    let clamped = max(device.minAvailableVideoZoomFactor, min(CGFloat(z), min(device.activeFormat.videoMaxZoomFactor, 10.0)))
                    device.videoZoomFactor = clamped
                    self.currentZoom = Float(clamped)
                }

                if let fm = cmd.focus_mode {
                    self.focusMode = fm
                    switch fm {
                    case "auto":
                        if device.isFocusModeSupported(.continuousAutoFocus) {
                            device.focusMode = .continuousAutoFocus
                        }
                    case "locked":
                        if device.isFocusModeSupported(.locked) {
                            device.focusMode = .locked
                        }
                    case "manual":
                        let pos = max(0.0, min(1.0, cmd.focus_position ?? self.focusPosition))
                        self.focusPosition = pos
                        if device.isLockingFocusWithCustomLensPositionSupported {
                            device.setFocusModeLocked(lensPosition: pos, completionHandler: nil)
                        }
                    default:
                        break
                    }
                } else if let pos = cmd.focus_position, self.focusMode == "manual" {
                    let clamped = max(0.0, min(1.0, pos))
                    self.focusPosition = clamped
                    if device.isLockingFocusWithCustomLensPositionSupported {
                        device.setFocusModeLocked(lensPosition: clamped, completionHandler: nil)
                    }
                }

                if let em = cmd.exposure_mode {
                    self.exposureMode = em
                    switch em {
                    case "auto":
                        if device.isExposureModeSupported(.continuousAutoExposure) {
                            device.exposureMode = .continuousAutoExposure
                        }
                    case "locked":
                        if device.isExposureModeSupported(.locked) {
                            device.exposureMode = .locked
                        }
                    case "manual":
                        let targetIso = cmd.iso ?? self.iso
                        let targetShut = cmd.shutter_denominator ?? self.shutterDenom
                        self.applyManualExposure(device: device, iso: targetIso, shutterDenom: targetShut)
                    default:
                        break
                    }
                } else if self.exposureMode == "manual", (cmd.iso != nil || cmd.shutter_denominator != nil) {
                    let targetIso = cmd.iso ?? self.iso
                    let targetShut = cmd.shutter_denominator ?? self.shutterDenom
                    self.applyManualExposure(device: device, iso: targetIso, shutterDenom: targetShut)
                }

                if let ev = cmd.exposure_bias {
                    let clamped = max(device.minExposureTargetBias, min(device.maxExposureTargetBias, ev))
                    device.setExposureTargetBias(clamped, completionHandler: nil)
                    self.exposureBias = clamped
                }

                if let wb = cmd.wb_mode {
                    self.wbMode = wb
                    switch wb {
                    case "auto":
                        if device.isWhiteBalanceModeSupported(.continuousAutoWhiteBalance) {
                            device.whiteBalanceMode = .continuousAutoWhiteBalance
                        }
                    case "locked":
                        if device.isWhiteBalanceModeSupported(.locked) {
                            device.whiteBalanceMode = .locked
                        }
                    case "manual":
                        let temp = cmd.wb_temperature ?? self.wbTemp
                        let tint = cmd.wb_tint ?? self.wbTint
                        self.applyManualWhiteBalance(device: device, temp: temp, tint: tint)
                    default:
                        break
                    }
                } else if self.wbMode == "manual", (cmd.wb_temperature != nil || cmd.wb_tint != nil) {
                    let temp = cmd.wb_temperature ?? self.wbTemp
                    let tint = cmd.wb_tint ?? self.wbTint
                    self.applyManualWhiteBalance(device: device, temp: temp, tint: tint)
                }

                if let torch = cmd.torch_level, device.hasTorch {
                    self.torchLevel = max(0.0, min(1.0, torch))
                    if self.torchLevel <= 0.01 {
                        device.torchMode = .off
                    } else {
                        try? device.setTorchModeOn(level: self.torchLevel)
                    }
                }

                device.unlockForConfiguration()
            } catch {
                print("[OpenCamo] lockForConfiguration error: \(error)")
            }

            if needsEncoderReconfig {
                let isPortrait = (self.orientation == "portrait")
                let encW = Int32(isPortrait ? self.targetHeight : self.targetWidth)
                let encH = Int32(isPortrait ? self.targetWidth : self.targetHeight)
                self.encoder.configure(
                    width: encW,
                    height: encH,
                    fps: self.targetFps,
                    bitrateMbps: self.targetBitrateMbps,
                    codec: self.targetCodec,
                    hdr10Bit: self.targetHdr10Bit
                )
            } else if cmd.request_keyframe == true {
                self.encoder.requestKeyframe()
            }

            let snapLens = self.currentLensId
            let snapRes = "\(self.targetWidth)x\(self.targetHeight)"
            let snapFps = self.targetFps
            let snapBitrate = self.targetBitrateMbps
            let snapCodec = self.targetCodec
            let snapHdr = self.targetHdr10Bit
            DispatchQueue.main.async {
                self.activeLensId = snapLens
                self.resolutionLabel = snapRes
                self.fps = snapFps
                self.bitrateMbps = snapBitrate
                self.codec = snapCodec
                self.hdr10Bit = snapHdr
            }
        }
    }

    private func applyManualExposure(device: AVCaptureDevice, iso: Float, shutterDenom: Float) {
        let fmt = device.activeFormat
        let clampedIso = max(fmt.minISO, min(fmt.maxISO, iso))
        let desiredSec = 1.0 / Double(max(10.0, shutterDenom))
        let minSec = CMTimeGetSeconds(fmt.minExposureDuration)
        let maxSec = CMTimeGetSeconds(fmt.maxExposureDuration)
        let clampedSec = max(minSec, min(maxSec, desiredSec))
        let duration = CMTime(seconds: clampedSec, preferredTimescale: 1_000_000)

        device.setExposureModeCustom(duration: duration, iso: clampedIso, completionHandler: nil)
        self.iso = clampedIso
        self.shutterDenom = Float(1.0 / max(clampedSec, 0.00001))
    }

    private func applyManualWhiteBalance(device: AVCaptureDevice, temp: Float, tint: Float) {
        let tt = AVCaptureDevice.WhiteBalanceTemperatureAndTintValues(
            temperature: max(2000.0, min(9000.0, temp)),
            tint: max(-150.0, min(150.0, tint))
        )
        var gains = device.deviceWhiteBalanceGains(for: tt)
        let maxG = device.maxWhiteBalanceGain
        gains.redGain = max(1.0, min(maxG, gains.redGain))
        gains.greenGain = max(1.0, min(maxG, gains.greenGain))
        gains.blueGain = max(1.0, min(maxG, gains.blueGain))
        device.setWhiteBalanceModeLocked(with: gains, completionHandler: nil)
        self.wbTemp = tt.temperature
        self.wbTint = tt.tint
    }

    private func applyFormatLocked(
        device: AVCaptureDevice,
        width: Int,
        height: Int,
        fps: Int,
        hdr10Bit: Bool
    ) {
        let targetFps = Double(fps)
        var bestFormat: AVCaptureDevice.Format?
        var bestScore = Int.min

        for fmt in device.formats {
            let dims = CMVideoFormatDescriptionGetDimensions(fmt.formatDescription)
            let supportsFps = fmt.videoSupportedFrameRateRanges.contains {
                $0.minFrameRate <= targetFps && $0.maxFrameRate >= targetFps
            }
            if !supportsFps { continue }

            let mediaSubType = CMFormatDescriptionGetMediaSubType(fmt.formatDescription)
            let is10Bit = (mediaSubType == kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange)
            let is420v = (mediaSubType == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange)
            let is420f = (mediaSubType == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange)
            if !is10Bit && !is420v && !is420f { continue }

            var score = 0
            if Int(dims.width) == width && Int(dims.height) == height {
                score += 5000
            } else {
                let diff = abs(Int(dims.width) - width) + abs(Int(dims.height) - height)
                score -= diff * 2
            }

            // CRITICAL FIX FOR 3x ZOOM BUG:
            // Modern 48MP iPhones expose narrow-FOV center-cropped 1080p/4K formats (~24-35 deg FOV)
            // alongside full-sensor wide-FOV binned formats (~68-78 deg FOV)!
            // Strongly reward the widest physical `videoFieldOfView` and `isVideoBinned` so 1x is 100% TRUE FULL SENSOR FOV!
            score += Int(fmt.videoFieldOfView * 25.0)
            if width <= 1920 && fmt.isVideoBinned {
                score += 400
            }

            if hdr10Bit && is10Bit {
                score += 600
            } else if !hdr10Bit && is420v {
                score += 500
            } else if !hdr10Bit && is420f {
                score += 250
            }

            if score > bestScore {
                bestScore = score
                bestFormat = fmt
            }
        }

        guard let chosen = bestFormat else { return }
        do {
            try device.lockForConfiguration()
            device.activeFormat = chosen
            // Always restore natural 1.0x optical FOV after format switch unless user zoomed in
            let targetZ = max(device.minAvailableVideoZoomFactor, min(CGFloat(self.currentZoom), device.activeFormat.videoMaxZoomFactor))
            device.videoZoomFactor = targetZ
            if let range = chosen.videoSupportedFrameRateRanges.first(where: {
                $0.minFrameRate <= targetFps && $0.maxFrameRate >= targetFps
            }) ?? chosen.videoSupportedFrameRateRanges.max(by: { $0.maxFrameRate < $1.maxFrameRate }) {
                let desired = CMTime(value: 1, timescale: CMTimeScale(max(1, fps)))
                let clamped: CMTime
                if CMTimeCompare(desired, range.minFrameDuration) < 0 {
                    clamped = range.minFrameDuration
                } else if CMTimeCompare(desired, range.maxFrameDuration) > 0 {
                    clamped = range.maxFrameDuration
                } else {
                    clamped = desired
                }
                device.activeVideoMinFrameDuration = clamped
                device.activeVideoMaxFrameDuration = clamped
            }
            device.unlockForConfiguration()
        } catch {
            print("[OpenCamo] Failed to set activeFormat: \(error)")
        }
    }

    private func applyConnectionSettingsLocked() {
        guard let conn = videoOutput.connection(with: .video) else { return }
        if #available(iOS 17.0, *) {
            let angle: CGFloat
            switch orientation {
            case "landscape_left": angle = 180
            case "portrait": angle = 90
            default: angle = 0
            }
            if conn.isVideoRotationAngleSupported(angle) {
                conn.videoRotationAngle = angle
            }
        } else {
            if conn.isVideoOrientationSupported {
                switch orientation {
                case "landscape_left": conn.videoOrientation = .landscapeLeft
                case "portrait": conn.videoOrientation = .portrait
                default: conn.videoOrientation = .landscapeRight
                }
            }
        }

        if conn.isVideoStabilizationSupported {
            switch stabilization {
            case "off": conn.preferredVideoStabilizationMode = .off
            case "cinematic": conn.preferredVideoStabilizationMode = .cinematic
            case "cinematic_extended": conn.preferredVideoStabilizationMode = .cinematicExtended
            default: conn.preferredVideoStabilizationMode = .standard
            }
        }
    }

    func buildTelemetry(includeLenses: Bool = true) -> DeviceTelemetry {
        let thermalStr: String
        switch ProcessInfo.processInfo.thermalState {
        case .nominal: thermalStr = "nominal"
        case .fair: thermalStr = "fair"
        case .serious: thermalStr = "serious"
        case .critical: thermalStr = "critical"
        @unknown default: thermalStr = "nominal"
        }

        let batLevel = UIDevice.current.batteryLevel
        let charging = UIDevice.current.batteryState == .charging || UIDevice.current.batteryState == .full

        return DeviceTelemetry(
            device_name: UIDevice.current.name,
            model: deviceHardwareModel(),
            ios_version: UIDevice.current.systemVersion,
            battery_level: batLevel < 0 ? 1.0 : batLevel,
            battery_charging: charging,
            thermal_state: thermalStr,
            active_lens_id: currentLensId,
            width: targetWidth,
            height: targetHeight,
            fps: targetFps,
            actual_fps: actualFps,
            bitrate_mbps: Float(targetBitrateMbps),
            codec: targetCodec,
            hdr_10bit: targetHdr10Bit,
            zoom: currentZoom,
            focus_mode: focusMode,
            focus_position: focusPosition,
            exposure_mode: exposureMode,
            iso: iso,
            shutter_denominator: shutterDenom,
            exposure_bias: exposureBias,
            wb_mode: wbMode,
            wb_temperature: wbTemp,
            wb_tint: wbTint,
            torch_level: torchLevel,
            stabilization: stabilization,
            orientation: orientation,
            dim_screen: dimScreen,
            lenses: includeLenses ? availableLenses : []
        )
    }

    // MARK: - AVCaptureVideoDataOutputSampleBufferDelegate
    func captureOutput(
        _ output: AVCaptureOutput,
        didOutput sampleBuffer: CMSampleBuffer,
        from connection: AVCaptureConnection
    ) {
        if shouldEncodeFrame?() ?? true {
            encoder.encode(sampleBuffer: sampleBuffer)
        }

        fpsFrameCount += 1
        let now = CFAbsoluteTimeGetCurrent()
        let elapsed = now - fpsWindowStart
        if elapsed >= 1.0 {
            let measured = Float(Double(fpsFrameCount) / elapsed)
            fpsFrameCount = 0
            fpsWindowStart = now
            DispatchQueue.main.async {
                self.actualFps = measured
            }
        }
    }
}

private func deviceHardwareModel() -> String {
    var systemInfo = utsname()
    uname(&systemInfo)
    let mirror = Mirror(reflecting: systemInfo.machine)
    return mirror.children.reduce("") { acc, el in
        guard let val = el.value as? Int8, val != 0 else { return acc }
        return acc + String(UnicodeScalar(UInt8(val)))
    }
}
