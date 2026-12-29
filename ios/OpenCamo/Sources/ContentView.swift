import AVFoundation
import SwiftUI

struct CameraPreviewView: UIViewRepresentable {
    let session: AVCaptureSession

    func makeUIView(context: Context) -> PreviewUIView {
        let view = PreviewUIView()
        view.previewLayer.session = session
        view.previewLayer.videoGravity = .resizeAspectFill
        return view
    }

    func updateUIView(_ uiView: PreviewUIView, context: Context) {}

    final class PreviewUIView: UIView {
        override class var layerClass: AnyClass {
            AVCaptureVideoPreviewLayer.self
        }

        var previewLayer: AVCaptureVideoPreviewLayer {
            layer as! AVCaptureVideoPreviewLayer
        }
    }
}

struct ContentView: View {
    @StateObject private var camera = CameraManager()
    @StateObject private var server = StreamServer()

    var body: some View {
        ZStack {
            CameraPreviewView(session: camera.session)
                .ignoresSafeArea()

            // OLED Burn-in & Thermal Saver overlay (controlled locally or from Windows Studio)
            if camera.dimScreen {
                Color.black.opacity(0.94)
                    .ignoresSafeArea()
                    .onTapGesture {
                        camera.dimScreen = false
                    }
                    .overlay(
                        VStack(spacing: 10) {
                            Image(systemName: "moon.zzz.fill")
                                .font(.system(size: 32))
                                .foregroundColor(.white.opacity(0.35))
                            Text("OpenCamo en vivo · Toca para iluminar pantalla")
                                .font(.footnote)
                                .foregroundColor(.white.opacity(0.4))
                        }
                    )
            } else {
                VStack {
                    // Top HUD bar
                    HStack(spacing: 10) {
                        HStack(spacing: 6) {
                            Circle()
                                .fill(server.clientConnected ? Color.green : Color.orange)
                                .frame(width: 9, height: 9)
                            Text(server.clientConnected ? "EN VIVO" : "ESPERANDO PC")
                                .font(.caption.bold())
                        }
                        .padding(.horizontal, 10)
                        .padding(.vertical, 6)
                        .background(.ultraThinMaterial, in: Capsule())

                        Text("\(camera.resolutionLabel) · \(Int(camera.actualFps.rounded()))fps · \(camera.bitrateMbps)M · \(camera.codec.rawValue.uppercased())")
                            .font(.caption.monospaced())
                            .padding(.horizontal, 10)
                            .padding(.vertical, 6)
                            .background(.ultraThinMaterial, in: Capsule())

                        Spacer()

                        Button {
                            camera.dimScreen = true
                        } label: {
                            Image(systemName: "moon.fill")
                                .font(.body)
                                .padding(8)
                                .background(.ultraThinMaterial, in: Circle())
                        }
                    }
                    .foregroundColor(.white)
                    .padding()

                    Spacer()

                    // Bottom lens selector + IP info
                    VStack(spacing: 10) {
                        HStack(spacing: 8) {
                            ForEach(camera.availableLenses, id: \.id) { lens in
                                Button {
                                    camera.switchLensLocal(lens.id)
                                } label: {
                                    Text(shortLensLabel(lens.id))
                                        .font(.caption.bold())
                                        .padding(.horizontal, 12)
                                        .padding(.vertical, 7)
                                        .background(
                                            camera.activeLensId == lens.id
                                                ? Color.blue
                                                : Color.black.opacity(0.55),
                                            in: Capsule()
                                        )
                                        .foregroundColor(.white)
                                }
                            }
                        }

                        Text("USB: Conecta cable a PC  |  Wi-Fi: \(server.localIpAddress):\(OpenCamoProtocol.defaultTcpPort)")
                            .font(.caption2.monospaced())
                            .foregroundColor(.white.opacity(0.85))
                            .padding(.horizontal, 12)
                            .padding(.vertical, 5)
                            .background(Color.black.opacity(0.55), in: Capsule())
                    }
                    .padding(.bottom, 20)
                }
            }
        }
        .statusBarHidden(true)
        .onAppear {
            UIApplication.shared.isIdleTimerDisabled = true
            camera.start()
            server.start(cameraManager: camera)
        }
        .onDisappear {
            UIApplication.shared.isIdleTimerDisabled = false
            server.stop()
            camera.stop()
        }
    }

    private func shortLensLabel(_ id: String) -> String {
        switch id {
        case "ultrawide": return "0.5x"
        case "wide": return "1x"
        case "telephoto": return "Tele"
        case "front": return "Frontal"
        default: return id
        }
    }
}
