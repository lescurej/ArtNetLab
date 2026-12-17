# ArtNetLab

ArtNetLab is a modern Tauri (Rust) desktop application for professional DMX lighting control and monitoring. Built with React and TypeScript frontend and Rust backend, it provides comprehensive Art-Net tools for lighting professionals.

## Features

### 🎛️ Art-Net Sender
- **512 Individual Faders**: Full DMX universe control with vertical sliders
- **Dual Input Methods**: 
  - Custom vertical sliders with smooth dragging
  - Numeric input fields with validation (0-255)
- **Master Control**: Global master fader with real-time scaling
- **Animation Engine**: Built-in animation patterns
  - **Sinusoid**: Smooth sine wave patterns
  - **Ramp**: Linear ramp up/down
  - **Square**: On/off square wave patterns
  - **Off**: Resets all channels to zero
- **Frequency Control**: Adjustable animation speed (0-100 Hz)
- **Quick Actions**: "All 0" and "All 255" buttons for instant testing
- **Real-time Feedback**: Visual sending indicator with LED-style blinking
- **Configurable Output**: Customizable target IP, port, net, subnet, and universe
- **Variable Send Rate**: Configurable FPS (default 44 Hz)

### 📊 Art-Net Monitor
- **Real-time Visualization**: Live grid display of incoming DMX values
- **Multi-Universe Support**: Monitor multiple universes simultaneously
- **Interactive Tooltips**: Hover over channels for detailed information
  - Current channel value
  - 10-second history graph with oscilloscope-style visualization
  - Frame count and timing data
- **Universe Tabs**: Easy switching between active universes
- **Auto-cleanup**: Automatically removes inactive universes after 10 seconds
- **Color-coded Display**: Visual intensity representation
- **Responsive Layout**: Adapts to window size with optimal channel grid

### �� Record & Playback
- **JSON Lines Format**: Industry-standard recording format
- **Frame-perfect Timing**: Preserves original timing and sequencing
- **Universe Preservation**: Maintains net/subnet/universe addressing
- **Real-time Recording**: Captures incoming Art-Net data during monitoring
- **Playback Control**: Start/stop playback with original timing
- **File Management**: Easy file selection and management

### Discover
- ArtPoll scan on the local subnet broadcasts, the sender target, and optional extra addresses
- Periodic scan interval saved with the monitor and sender settings (`0` disables it)
- Apply a discovered node IP as the sender target

### RDM
- Scan a unicast Art-Net node for RDM fixtures
- Set DMX start address and toggle identify
- Requires a response from the fixture; a missing reply is reported as an error
- If the sender is running, it pauses for the scan and restarts afterward

### ⚙️ Advanced Configuration
- **Persistent Settings**: All configurations saved locally
- **Network Configuration**:
  - Monitor: Bind IP and port settings
  - Sender: Target IP, port, net, subnet, universe, and frequency
- **Art-Net Compliance**: Full Art-Net 4 protocol support
- **Cross-platform**: Works on macOS, Windows, and Linux

### 🎨 User Interface
- **Modern Design**: Clean, professional interface
- **Tabbed Navigation**: Monitor, Sender, Record/Play, Discover, and RDM
- **Responsive Layout**: Adapts to different screen sizes
- **Keyboard Support**: Full keyboard navigation for sliders
- **Accessibility**: ARIA labels and screen reader support
- **Performance Optimized**: Smooth 60 FPS animations and updates

## Technical Specifications

- **Protocol**: Art-Net 4 (ArtDMX)
- **DMX Channels**: 512 channels per universe
- **Network**: UDP broadcast/unicast
- **Default Port**: 6454
- **Frame Rate**: Configurable (default 44 Hz)
- **Animation Rate**: 60 FPS internal
- **Recording Format**: JSON Lines (.jsonl)
- **History Buffer**: 10-second rolling buffer per channel

## Build & Run

### Prerequisites
- Rust stable
- Node.js
- pnpm

The Tauri CLI is the `@tauri-apps/cli` dev dependency. `cargo tauri` is not installed with this project.

### Launch the app
```bash
pnpm install
pnpm start
```

`pnpm dev` does the same thing. Tauri starts Vite itself.

### Production Build
```bash
pnpm build
```

## Usage

### Monitor Tab
1. Click the gear icon to open settings
2. Configure bind IP and port (default: 0.0.0.0:6454)
3. Click "Start Monitor" to begin receiving
4. Hover over channels to see detailed tooltips with history graphs
5. Use universe tabs to switch between active universes

### Sender Tab
1. Click the gear icon to configure target settings
2. Set target IP, port, net, subnet, universe, and frequency
3. Use individual faders or numeric inputs to control channels
4. Adjust master fader for global scaling
5. Select animation mode and frequency for automated patterns
6. Click "Start Sender" to begin transmission
7. Use "All 0" / "All 255" for quick testing

### Record/Play Tab
1. **Recording**: capture the selected universe into the waveform, then Save as JSONL or WAV
2. **Playback**: Load a recording and press Play. Playback follows the file timing and stops when the backend finishes
3. WAV files store net, subnet, and universe with the channel map. JSONL stores them on each frame
4. Playback target IP and port use the same sender settings as the Sender tab

### Discover Tab
1. Wait for the periodic scan, or press Scan network
2. Optional extra broadcast or unicast addresses, comma-separated
3. Use IP copies that address into the sender target

### RDM Tab
1. Set a unicast node IP in Sender settings (not a broadcast address)
2. Choose the DMX port on the gateway and press Scan RDM line
3. Select a fixture to set its DMX address or toggle identify

### Lab node
A local Art-Net node for checking Monitor, Record/Play, Discover, and RDM without hardware:

```bash
pnpm labnode
```

It listens on `0.0.0.0:6454` and answers ArtPoll broadcasts. UID `414c:00000001`.

- Monitor and Record see a chase broadcast to `255.255.255.255:6454`. Start the monitor on `0.0.0.0:6454`, then record that universe.
- Discover lists it after Scan network. Use IP copies the announced address into the sender target.
- RDM reaches it on that address, or on `127.0.0.1` when the sender target is still the broadcast address.
- Playback sent to the announced address is printed in the node terminal (`dmx ch1=…`).

## Network Configuration

- **Default Port**: 6454 (Art-Net standard)
- **Sender Default**: Broadcast to 255.255.255.255
- **Universe Addressing**: Follows Art-Net specification (SubUni = subnet << 4 | universe)
- **Firewall**: Ensure UDP port 6454 is open for your network interface

## File Structure

```
src/                          React UI
  App.tsx                     tabs, sender state, shared sender settings
  components/                 Monitor, Sender, Record/Play, Discover, RDM
  artnetUniverse.ts           universe field hints
  artdiscover.ts              discovery row types
  rdm.ts                      RDM fixture types
src-tauri/src/
  main.rs                     desktop entry
  lib.rs                      Tauri builder and command registration
  commands.rs                 invoke handlers
  artnet.rs                   ArtDMX encode, decode, UDP sockets
  state.rs                    receiver, sender, animation, playback tasks
  discovery.rs                ArtPoll / ArtPollReply
  rdm.rs                      ArtRdm and TOD discovery
  wav.rs                      8-bit multi-channel WAV plus address metadata
  settings.rs                 settings.json load and save
  bin/artnetlab-node.rs       local Art-Net node used to exercise the app
```

## Releases CI

- Tagged commits `v*` trigger a multi-OS Tauri build and create a GitHub Release with DMG (macOS), Windows, and Linux installers.
- Configure required secrets before tagging. See `docs/release-ci.md`.
