import AVFoundation
import SwiftUI

struct CameraPreviewView: UIViewRepresentable {
    let session: AVCaptureSession
    var onTap: ((CGPoint, CGPoint) -> Void)?

    func makeUIView(context: Context) -> PreviewUIView {
        let view = PreviewUIView()
        view.backgroundColor = .black
        view.previewLayer.session = session
        // Use .resizeAspect so the iPhone screen shows the TRUE 100% uncropped 16:9 frame sent to PC!
        view.previewLayer.videoGravity = .resizeAspect
        let tap = UITapGestureRecognizer(target: context.coordinator, action: #selector(Coordinator.handleTap(_:)))
        view.addGestureRecognizer(tap)
        return view
    }

    func updateUIView(_ uiView: PreviewUIView, context: Context) {
        context.coordinator.onTap = onTap
    }

    func makeCoordinator() -> Coordinator {
        Coordinator(onTap: onTap)
    }

    final class Coordinator: NSObject {
        var onTap: ((CGPoint, CGPoint) -> Void)?
        init(onTap: ((CGPoint, CGPoint) -> Void)?) { self.onTap = onTap }

        @objc func handleTap(_ gesture: UITapGestureRecognizer) {
            guard let view = gesture.view as? PreviewUIView else { return }
            let loc = gesture.location(in: view)
            let devicePt = view.previewLayer.captureDevicePointConverted(fromLayerPoint: loc)
            onTap?(loc, devicePt)
        }
    }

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

    @State private var showConnectionCard = true
    @State private var showGrid = false
    @State private var focusReticlePos: CGPoint? = nil
    @State private var focusReticleVisible = false

    private var accentYellow: Color { Color(red: 1.0, green: 0.82, blue: 0.08) }

    var body: some View {
        ZStack {
            Color.black.ignoresSafeArea()

            // Fullscreen Pro Camera Viewfinder
            CameraPreviewView(session: camera.session) { screenPt, devicePt in
                camera.tapToFocus(normalizedPoint: devicePt)
                focusReticlePos = screenPt
                withAnimation(.easeOut(duration: 0.16)) {
                    focusReticleVisible = true
                }
                DispatchQueue.main.asyncAfter(deadline: .now() + 1.1) {
                    withAnimation(.easeIn(duration: 0.25)) {
                        focusReticleVisible = false
                    }
                }
            }
            .ignoresSafeArea()

            // Optional Rule of Thirds Studio Grid
            if showGrid && !camera.dimScreen {
                StudioGridOverlay()
                    .ignoresSafeArea()
                    .allowsHitTesting(false)
            }

            // Animated Tap-to-Focus Reticle
            if let pos = focusReticlePos, focusReticleVisible, !camera.dimScreen {
                RoundedRectangle(cornerRadius: 4)
                    .stroke(accentYellow, lineWidth: 1.6)
                    .frame(width: 72, height: 72)
                    .position(pos)
                    .allowsHitTesting(false)
            }

            // Top & Bottom subtle cinematic gradients so HUD is always ultra-crisp
            if !camera.dimScreen {
                VStack(spacing: 0) {
                    LinearGradient(
                        colors: [Color.black.opacity(0.65), Color.clear],
                        startPoint: .top,
                        endPoint: .bottom
                    )
                    .frame(height: 120)

                    Spacer()

                    LinearGradient(
                        colors: [Color.clear, Color.black.opacity(0.78)],
                        startPoint: .top,
                        endPoint: .bottom
                    )
                    .frame(height: 210)
                }
                .ignoresSafeArea()
                .allowsHitTesting(false)
            }

            // OLED Blackout Mode (for 6+ hour streams without screen burn-in or heat)
            if camera.dimScreen {
                Color.black
                    .ignoresSafeArea()
                    .onTapGesture {
                        withAnimation(.easeInOut(duration: 0.2)) {
                            camera.dimScreen = false
                        }
                    }
                    .overlay(
                        VStack(spacing: 12) {
                            Image(systemName: "moon.zzz.fill")
                                .font(.system(size: 34, weight: .light))
                                .foregroundColor(.white.opacity(0.28))
                            Text(server.clientConnected ? "OpenCamo · Transmitiendo en vivo" : "OpenCamo · Pantalla apagada")
                                .font(.system(size: 13, weight: .semibold))
                                .foregroundColor(.white.opacity(0.36))
                            Text("Toca en cualquier lugar para ver la cámara")
                                .font(.caption2)
                                .foregroundColor(.white.opacity(0.22))
                        }
                    )
            } else {
                // === PRO CAMERA HUD ===
                VStack(spacing: 0) {
                    topStudioBar
                        .padding(.horizontal, 16)
                        .padding(.top, 8)

                    Spacer()

                    bottomStudioDock
                        .padding(.horizontal, 16)
                        .padding(.bottom, 14)
                }
            }
        }
        .preferredColorScheme(.dark)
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

    // MARK: - Top Telemetry & Action Bar
    private var topStudioBar: some View {
        HStack(spacing: 10) {
            // Live Connection Status Pill
            HStack(spacing: 7) {
                Circle()
                    .fill(server.clientConnected ? Color.green : accentYellow)
                    .frame(width: 8, height: 8)
                    .shadow(color: (server.clientConnected ? Color.green : accentYellow).opacity(0.8), radius: 4)

                Text(server.connectionBadge)
                    .font(.system(size: 11, weight: .bold, design: .rounded))
                    .tracking(0.6)
            }
            .foregroundColor(.white)
            .padding(.horizontal, 11)
            .padding(.vertical, 7)
            .background(.ultraThinMaterial, in: Capsule())
            .overlay(Capsule().stroke(Color.white.opacity(0.14), lineWidth: 1))

            // Video Format Pill
            HStack(spacing: 6) {
                Text(shortRes(camera.resolutionLabel))
                    .fontWeight(.bold)
                    .foregroundColor(accentYellow)
                Text("·")
                    .foregroundColor(.white.opacity(0.4))
                Text("\(Int(max(Double(camera.fps), Double(camera.actualFps.rounded()))))")
                    .fontWeight(.semibold)
                Text("·")
                    .foregroundColor(.white.opacity(0.4))
                Text(camera.codec.rawValue.uppercased())
                    .fontWeight(.semibold)
                if server.clientConnected && server.txMbps > 0.1 {
                    Text("·")
                        .foregroundColor(.white.opacity(0.4))
                    Text(String(format: "%.1fM", server.txMbps))
                        .foregroundColor(.green)
                        .fontWeight(.bold)
                }
            }
            .font(.system(size: 11, design: .monospaced))
            .foregroundColor(.white)
            .padding(.horizontal, 11)
            .padding(.vertical, 7)
            .background(.ultraThinMaterial, in: Capsule())
            .overlay(Capsule().stroke(Color.white.opacity(0.14), lineWidth: 1))

            Spacer()

            // Quick Studio Controls
            HStack(spacing: 8) {
                hudCircleButton(
                    icon: showGrid ? "grid" : "grid",
                    active: showGrid
                ) {
                    showGrid.toggle()
                }

                hudCircleButton(
                    icon: camera.torchOn ? "bolt.fill" : "bolt.slash.fill",
                    active: camera.torchOn
                ) {
                    camera.toggleTorchLocal()
                }

                hudCircleButton(
                    icon: "arrow.triangle.2.circlepath.camera.fill",
                    active: camera.activeLensId == "front"
                ) {
                    camera.flipFrontBackLocal()
                }

                hudCircleButton(
                    icon: "moon.fill",
                    active: false
                ) {
                    withAnimation(.easeInOut(duration: 0.2)) {
                        camera.dimScreen = true
                    }
                }
            }
        }
    }

    // MARK: - Bottom Lens Wheel + Connection Card
    private var bottomStudioDock: some View {
        VStack(spacing: 12) {
            // Native iOS Pro Circular Lens Switcher
            HStack(spacing: 8) {
                ForEach(camera.availableLenses, id: \.id) { lens in
                    let isSelected = camera.activeLensId == lens.id
                    Button {
                        withAnimation(.spring(response: 0.25, dampingFraction: 0.78)) {
                            camera.switchLensLocal(lens.id)
                        }
                    } label: {
                        Text(proLensLabel(lens.id))
                            .font(.system(size: isSelected ? 13 : 11.5, weight: .bold, design: .rounded))
                            .foregroundColor(isSelected ? accentYellow : .white.opacity(0.85))
                            .frame(width: isSelected ? 44 : 38, height: isSelected ? 44 : 38)
                            .background(
                                Circle()
                                    .fill(isSelected ? Color.black.opacity(0.75) : Color.black.opacity(0.42))
                            )
                            .overlay(
                                Circle()
                                    .stroke(isSelected ? accentYellow : Color.white.opacity(0.22), lineWidth: isSelected ? 1.8 : 1)
                            )
                    }
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .background(.ultraThinMaterial, in: Capsule())
            .overlay(Capsule().stroke(Color.white.opacity(0.14), lineWidth: 1))

            // Connection & Wi-Fi Info Card (Clean Frosted Glass)
            VStack(spacing: 8) {
                HStack {
                    Image(systemName: server.clientConnected ? "cable.connector" : "antenna.radiowaves.left.and.right")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundColor(server.clientConnected ? .green : accentYellow)

                    Text(server.clientEndpointDescription)
                        .font(.system(size: 12.5, weight: .semibold))
                        .foregroundColor(.white)

                    Spacer()

                    Button {
                        withAnimation(.easeInOut(duration: 0.2)) {
                            showConnectionCard.toggle()
                        }
                    } label: {
                        Image(systemName: showConnectionCard ? "chevron.down" : "chevron.up")
                            .font(.system(size: 12, weight: .bold))
                            .foregroundColor(.white.opacity(0.7))
                            .padding(6)
                    }
                }

                if showConnectionCard {
                    Divider().background(Color.white.opacity(0.15))

                    HStack(spacing: 12) {
                        // USB Badge
                        HStack(spacing: 6) {
                            Image(systemName: "cable.connector.horizontal")
                                .foregroundColor(.cyan)
                            VStack(alignment: .leading, spacing: 1) {
                                Text("Cable USB")
                                    .font(.system(size: 10, weight: .bold))
                                    .foregroundColor(.white.opacity(0.65))
                                Text(server.listenStatus)
                                    .font(.system(size: 11, weight: .semibold, design: .monospaced))
                                    .foregroundColor(.white)
                            }
                        }

                        Spacer()

                        // Wi-Fi IP Box
                        HStack(spacing: 6) {
                            Image(systemName: "wifi")
                                .foregroundColor(.green)
                            VStack(alignment: .trailing, spacing: 1) {
                                Text("Wi-Fi (escribe en PC)")
                                    .font(.system(size: 10, weight: .bold))
                                    .foregroundColor(.white.opacity(0.65))
                                Text("\(server.localIpAddress):\(OpenCamoProtocol.defaultTcpPort)")
                                    .font(.system(size: 11.5, weight: .bold, design: .monospaced))
                                    .foregroundColor(accentYellow)
                            }
                        }
                    }
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 16, style: .continuous)
                    .stroke(Color.white.opacity(0.15), lineWidth: 1)
            )
        }
    }

    private func hudCircleButton(icon: String, active: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: icon)
                .font(.system(size: 13.5, weight: .semibold))
                .foregroundColor(active ? .black : .white)
                .frame(width: 34, height: 34)
                .background(
                    Circle().fill(active ? accentYellow : Color.black.opacity(0.45))
                )
                .overlay(
                    Circle().stroke(Color.white.opacity(active ? 0.0 : 0.18), lineWidth: 1)
                )
        }
    }

    private func proLensLabel(_ id: String) -> String {
        switch id {
        case "ultrawide": return "0.5×"
        case "wide": return "1×"
        case "telephoto": return "Tele"
        case "front": return "Self"
        default: return id
        }
    }

    private func shortRes(_ res: String) -> String {
        if res.contains("3840") { return "4K" }
        if res.contains("1920") { return "1080p" }
        return "720p"
    }
}

private struct StudioGridOverlay: View {
    var body: some View {
        GeometryReader { geo in
            Path { path in
                let w = geo.size.width
                let h = geo.size.height
                path.move(to: CGPoint(x: w / 3, y: 0))
                path.addLine(to: CGPoint(x: w / 3, y: h))
                path.move(to: CGPoint(x: 2 * w / 3, y: 0))
                path.addLine(to: CGPoint(x: 2 * w / 3, y: h))
                path.move(to: CGPoint(x: 0, y: h / 3))
                path.addLine(to: CGPoint(x: w, y: h / 3))
                path.move(to: CGPoint(x: 0, y: 2 * h / 3))
                path.addLine(to: CGPoint(x: w, y: 2 * h / 3))
            }
            .stroke(Color.white.opacity(0.28), lineWidth: 0.75)
        }
    }
}
