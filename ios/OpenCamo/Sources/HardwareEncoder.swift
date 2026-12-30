import CoreMedia
import Foundation
import VideoToolbox

final class HardwareEncoder {
    private var session: VTCompressionSession?
    private let queue = DispatchQueue(label: "io.opencamo.encoder", qos: .userInteractive)
    private var forceNextKeyframe = true

    private(set) var width: Int32 = 1920
    private(set) var height: Int32 = 1080
    private(set) var fps: Int = 60
    private(set) var bitrateMbps: Int = 24
    private(set) var codec: VideoCodecType = .hevc
    private(set) var hdr10Bit: Bool = false

    var onEncodedPacket: ((_ codec: VideoCodecType, _ isKeyframe: Bool, _ ptsMicros: UInt64, _ annexB: Data) -> Void)?

    func configure(
        width: Int32,
        height: Int32,
        fps: Int,
        bitrateMbps: Int,
        codec: VideoCodecType,
        hdr10Bit: Bool
    ) {
        queue.sync {
            self.width = width
            self.height = height
            self.fps = max(15, fps)
            self.bitrateMbps = max(4, min(100, bitrateMbps))
            self.codec = codec
            self.hdr10Bit = hdr10Bit
            self.recreateSessionLocked()
        }
    }

    func updateBitrate(mbps: Int) {
        queue.async {
            self.bitrateMbps = max(4, min(100, mbps))
            guard let session = self.session else { return }
            let bps = self.bitrateMbps * 1_000_000
            VTSessionSetProperty(session, key: kVTCompressionPropertyKey_AverageBitRate, value: bps as CFNumber)
            let bytesPerSecond = (bps / 8) * 5 / 4
            let limits: [CFNumber] = [bytesPerSecond as CFNumber, 1 as CFNumber]
            VTSessionSetProperty(session, key: kVTCompressionPropertyKey_DataRateLimits, value: limits as CFArray)
        }
    }

    func requestKeyframe() {
        queue.async {
            self.forceNextKeyframe = true
        }
    }

    func encode(sampleBuffer: CMSampleBuffer) {
        guard let imageBuffer = CMSampleBufferGetImageBuffer(sampleBuffer) else { return }
        let pts = CMSampleBufferGetPresentationTimeStamp(sampleBuffer)
        let duration = CMSampleBufferGetDuration(sampleBuffer)
        let pbWidth = Int32(CVPixelBufferGetWidth(imageBuffer))
        let pbHeight = Int32(CVPixelBufferGetHeight(imageBuffer))

        queue.async { [weak self] in
            guard let self = self else { return }
            if self.session == nil || self.width != pbWidth || self.height != pbHeight {
                self.width = pbWidth
                self.height = pbHeight
                self.recreateSessionLocked()
            }
            guard let session = self.session else { return }
            var frameProps: CFDictionary?
            if self.forceNextKeyframe {
                self.forceNextKeyframe = false
                frameProps = [kVTEncodeFrameOptionKey_ForceKeyFrame: kCFBooleanTrue!] as CFDictionary
            }

            var infoFlags = VTEncodeInfoFlags()
            VTCompressionSessionEncodeFrame(
                session,
                imageBuffer: imageBuffer,
                presentationTimeStamp: pts,
                duration: duration,
                frameProperties: frameProps,
                sourceFrameRefcon: nil,
                infoFlagsOut: &infoFlags
            )
        }
    }

    func invalidate() {
        queue.sync {
            if let session = self.session {
                VTCompressionSessionInvalidate(session)
                self.session = nil
            }
        }
    }

    deinit {
        invalidate()
    }

    private func recreateSessionLocked() {
        if let old = session {
            VTCompressionSessionInvalidate(old)
            session = nil
        }

        let cmCodec: CMVideoCodecType = (codec == .hevc) ? kCMVideoCodecType_HEVC : kCMVideoCodecType_H264
        let refcon = Unmanaged.passUnretained(self).toOpaque()

        var newSession: VTCompressionSession?
        let status = VTCompressionSessionCreate(
            allocator: kCFAllocatorDefault,
            width: width,
            height: height,
            codecType: cmCodec,
            encoderSpecification: nil,
            imageBufferAttributes: nil,
            compressedDataAllocator: nil,
            outputCallback: HardwareEncoder.outputCallback,
            refcon: refcon,
            compressionSessionOut: &newSession
        )

        guard status == noErr, let s = newSession else {
            print("[OpenCamo] VTCompressionSessionCreate failed: \(status)")
            return
        }

        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_RealTime, value: kCFBooleanTrue)
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_AllowFrameReordering, value: kCFBooleanFalse)
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_ExpectedFrameRate, value: fps as CFNumber)
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_MaxKeyFrameInterval, value: (fps * 3) as CFNumber)
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, value: 3.0 as CFNumber)

        // Explicit Rec.709 color tagging for accurate, natural Apple Camera skin tones & contrast
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_ColorPrimaries, value: kCMFormatDescriptionColorPrimaries_ITU_R_709_2)
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_TransferFunction, value: kCMFormatDescriptionTransferFunction_ITU_R_709_2)
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_YCbCrMatrix, value: kCMFormatDescriptionYCbCrMatrix_ITU_R_709_2)

        let bps = bitrateMbps * 1_000_000
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_AverageBitRate, value: bps as CFNumber)
        let bytesPerSec = (bps / 8) * 3 / 2
        let limits: [CFNumber] = [bytesPerSec as CFNumber, 1 as CFNumber]
        VTSessionSetProperty(s, key: kVTCompressionPropertyKey_DataRateLimits, value: limits as CFArray)

        if codec == .hevc {
            let profile: CFString = hdr10Bit
                ? kVTProfileLevel_HEVC_Main10_AutoLevel
                : kVTProfileLevel_HEVC_Main_AutoLevel
            VTSessionSetProperty(s, key: kVTCompressionPropertyKey_ProfileLevel, value: profile)
        } else {
            VTSessionSetProperty(
                s,
                key: kVTCompressionPropertyKey_ProfileLevel,
                value: kVTProfileLevel_H264_High_AutoLevel
            )
            VTSessionSetProperty(
                s,
                key: kVTCompressionPropertyKey_H264EntropyMode,
                value: kVTH264EntropyMode_CABAC
            )
        }

        VTCompressionSessionPrepareToEncodeFrames(s)
        self.session = s
        self.forceNextKeyframe = true
    }

    private static let outputCallback: VTCompressionOutputCallback = {
        refcon, _, status, _, sampleBuffer in
        guard status == noErr,
              let refcon = refcon,
              let sampleBuffer = sampleBuffer else { return }
        let encoder = Unmanaged<HardwareEncoder>.fromOpaque(refcon).takeUnretainedValue()
        encoder.handleEncodedSample(sampleBuffer)
    }

    private func handleEncodedSample(_ sampleBuffer: CMSampleBuffer) {
        guard let dataBuffer = CMSampleBufferGetDataBuffer(sampleBuffer) else { return }

        var isKeyframe = true
        if let attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, createIfNecessary: false) as? [[CFString: Any]],
           let first = attachments.first,
           let notSync = first[kCMSampleAttachmentKey_NotSync] as? Bool {
            isKeyframe = !notSync
        }

        var annexB = Data()
        let startCode: [UInt8] = [0x00, 0x00, 0x00, 0x01]

        // Prepend VPS/SPS/PPS parameter sets on every keyframe so decoders lock immediately
        if isKeyframe, let formatDesc = CMSampleBufferGetFormatDescription(sampleBuffer) {
            if codec == .hevc {
                var paramCount = 0
                CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(
                    formatDesc,
                    parameterSetIndex: 0,
                    parameterSetPointerOut: nil,
                    parameterSetSizeOut: nil,
                    parameterSetCountOut: &paramCount,
                    nalUnitHeaderLengthOut: nil
                )
                for i in 0..<paramCount {
                    var ptr: UnsafePointer<UInt8>?
                    var size = 0
                    let st = CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(
                        formatDesc,
                        parameterSetIndex: i,
                        parameterSetPointerOut: &ptr,
                        parameterSetSizeOut: &size,
                        parameterSetCountOut: nil,
                        nalUnitHeaderLengthOut: nil
                    )
                    if st == noErr, let ptr = ptr, size > 0 {
                        annexB.append(contentsOf: startCode)
                        annexB.append(ptr, count: size)
                    }
                }
            } else {
                var paramCount = 0
                CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                    formatDesc,
                    parameterSetIndex: 0,
                    parameterSetPointerOut: nil,
                    parameterSetSizeOut: nil,
                    parameterSetCountOut: &paramCount,
                    nalUnitHeaderLengthOut: nil
                )
                for i in 0..<paramCount {
                    var ptr: UnsafePointer<UInt8>?
                    var size = 0
                    let st = CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                        formatDesc,
                        parameterSetIndex: i,
                        parameterSetPointerOut: &ptr,
                        parameterSetSizeOut: &size,
                        parameterSetCountOut: nil,
                        nalUnitHeaderLengthOut: nil
                    )
                    if st == noErr, let ptr = ptr, size > 0 {
                        annexB.append(contentsOf: startCode)
                        annexB.append(ptr, count: size)
                    }
                }
            }
        }

        // Convert AVCC/HVCC 4-byte length-prefixed NAL units into Annex-B
        var totalLength = 0
        var rawPointer: UnsafeMutablePointer<Int8>?
        let blockStatus = CMBlockBufferGetDataPointer(
            dataBuffer,
            atOffset: 0,
            lengthAtOffsetOut: nil,
            totalLengthOut: &totalLength,
            dataPointerOut: &rawPointer
        )
        guard blockStatus == kCMBlockBufferNoErr, let rawPtr = rawPointer else { return }

        var offset = 0
        while offset + 4 <= totalLength {
            var nalLenBE: UInt32 = 0
            memcpy(&nalLenBE, rawPtr.advanced(by: offset), 4)
            let nalLen = Int(UInt32(bigEndian: nalLenBE))
            offset += 4
            guard nalLen > 0, offset + nalLen <= totalLength else { break }

            annexB.append(contentsOf: startCode)
            rawPtr.advanced(by: offset).withMemoryRebound(to: UInt8.self, capacity: nalLen) { u8Ptr in
                annexB.append(u8Ptr, count: nalLen)
            }
            offset += nalLen
        }

        let pts = CMSampleBufferGetPresentationTimeStamp(sampleBuffer)
        let ptsMicros = UInt64(max(0.0, CMTimeGetSeconds(pts)) * 1_000_000.0)
        onEncodedPacket?(codec, isKeyframe, ptsMicros, annexB)
    }
}
