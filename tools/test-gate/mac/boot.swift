// SPDX-License-Identifier: MPL-2.0
// Compile on Apple silicon with the virtualization entitlement. This is the
// supervised process itself. There is no VM server left running after it dies.
import Darwin
import Foundation
import Virtualization

private let image = URL(fileURLWithPath: "/Library/Application Support/BeamCraft/Dispatcher/image",
                        isDirectory: true)

private func abortBoot(_ message: String) -> Never {
    FileHandle.standardError.write(Data("INCOMPLETE: \(message)\n".utf8))
    exit(75)
}

private func clone(_ name: String, to job: URL) throws -> URL {
    let source = image.appendingPathComponent(name)
    let target = job.appendingPathComponent(name)
    // Refuse to copy tens of gigabytes if APFS cloning is unavailable.
    guard clonefile(source.path, target.path, 0) == 0 else {
        throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno))
    }
    try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: target.path)
    return target
}

@MainActor
private func configuration(_ job: URL) throws -> VZVirtualMachineConfiguration {
    let hardware = try Data(contentsOf: image.appendingPathComponent("HardwareModel"))
    let identifier = try Data(contentsOf: image.appendingPathComponent("MachineIdentifier"))
    guard let model = VZMacHardwareModel(dataRepresentation: hardware), model.isSupported,
          let machine = VZMacMachineIdentifier(dataRepresentation: identifier) else {
        abortBoot("the Mac image is not compatible with this host")
    }
    let platform = VZMacPlatformConfiguration()
    platform.hardwareModel = model
    platform.machineIdentifier = machine
    platform.auxiliaryStorage = VZMacAuxiliaryStorage(contentsOf: try clone("AuxiliaryStorage", to: job))

    let config = VZVirtualMachineConfiguration()
    config.platform = platform
    config.bootLoader = VZMacOSBootLoader()
    config.cpuCount = 4
    config.memorySize = 8 * 1024 * 1024 * 1024
    let disk = try VZDiskImageStorageDeviceAttachment(url: clone("Disk.img", to: job), readOnly: false)
    config.storageDevices = [VZVirtioBlockDeviceConfiguration(attachment: disk)]
    let graphics = VZMacGraphicsDeviceConfiguration()
    graphics.displays = [VZMacGraphicsDisplayConfiguration(widthInPixels: 1280,
                                                           heightInPixels: 800, pixelsPerInch: 80)]
    config.graphicsDevices = [graphics]
    config.networkDevices = []
    let share = VZVirtioFileSystemDeviceConfiguration(
        tag: VZVirtioFileSystemDeviceConfiguration.macOSGuestAutomountTag)
    share.share = VZMultipleDirectoryShare(directories: [
        "input": VZSharedDirectory(url: job.appendingPathComponent("input"), readOnly: true),
        "output": VZSharedDirectory(url: job.appendingPathComponent("output"), readOnly: false)
    ])
    config.directorySharingDevices = [share]
    try config.validate()
    return config
}

@main
struct Boot {
    @MainActor static func main() throws {
        guard CommandLine.arguments.count == 2, let path = CommandLine.arguments.last else {
            abortBoot("missing private job directory")
        }
        let job = URL(fileURLWithPath: path, isDirectory: true)
        let done = job.appendingPathComponent("output/complete")
        let vm = VZVirtualMachine(configuration: try configuration(job))
        let deadline = DispatchTime.now() + .seconds(2 * 3600)
        let timer = DispatchSource.makeTimerSource(queue: .main)
        timer.schedule(deadline: .now() + .seconds(1), repeating: .seconds(1))
        timer.setEventHandler {
            if vm.state == .error || vm.state == .stopped || DispatchTime.now() >= deadline {
                abortBoot("guest stopped or exceeded the VM watchdog")
            }
            // The guest can only request shutdown. Rust checks the receipt and
            // allowlist after the VM has gone away before recording a PASS.
            let attributes = try? FileManager.default.attributesOfItem(atPath: done.path)
            if attributes?[.type] as? FileAttributeType == .typeRegular {
                timer.cancel()
                vm.stop { error in
                    if let error = error { abortBoot(error.localizedDescription) }
                    exit(EXIT_SUCCESS)
                }
            }
        }
        vm.start { result in
            if case let .failure(error) = result { abortBoot(error.localizedDescription) }
            timer.resume()
        }
        RunLoop.main.run()
    }
}
