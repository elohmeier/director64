// Zero-dependency Windows WASAPI loopback PCM WAV recorder for Director64.
// Compile with built-in .NET Framework csc.exe:
//   C:\Windows\Microsoft.NET\Framework64\v4.0.30319\csc.exe /optimize+ /out:wasapi_loopback.exe wasapi_loopback.cs
// Usage:
//   wasapi_loopback.exe <output.wav> <stop_sentinel_path> [max_seconds]
using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading;

namespace Director64Audio {
    [ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")]
    class MMDeviceEnumeratorCom {}

    [ComImport, Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IMMDeviceEnumerator {
        int EnumAudioEndpoints(int dataFlow, int stateMask, out IntPtr devices);
        int GetDefaultAudioEndpoint(int dataFlow, int role, out IMMDevice endpoint);
    }

    [ComImport, Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IMMDevice {
        int Activate(ref Guid iid, int clsCtx, IntPtr activationParams, [MarshalAs(UnmanagedType.IUnknown)] out object iface);
    }

    [ComImport, Guid("1CB9AD4C-DBFA-4c32-B178-C2F568A703B2"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IAudioClient {
        int Initialize(int shareMode, int streamFlags, long hnsBufferDuration, long hnsPeriodicity, IntPtr format, IntPtr audioSessionGuid);
        int GetBufferSize(out uint numBufferFrames);
        int GetStreamLatency(out long latency);
        int GetCurrentPadding(out uint numPaddingFrames);
        int IsFormatSupported(int shareMode, IntPtr format, out IntPtr closestMatch);
        int GetMixFormat(out IntPtr deviceFormatPointer);
        int GetDevicePeriod(out long defaultPeriod, out long minPeriod);
        int Start();
        int Stop();
        int Reset();
        int SetEventHandle(IntPtr eventHandle);
        int GetService(ref Guid riid, [MarshalAs(UnmanagedType.IUnknown)] out object ppv);
    }

    [ComImport, Guid("C8ADBD64-E71E-48a0-A4DE-185C395CD317"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IAudioCaptureClient {
        int GetBuffer(out IntPtr data, out uint numFramesToRead, out uint flags, out ulong devicePosition, out ulong qpcPosition);
        int ReleaseBuffer(uint numFramesRead);
        int GetNextPacketSize(out uint numFramesInNextPacket);
    }

    [ComImport, Guid("F294ACFC-3146-4483-A7BF-ADDCA7C260E2"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IAudioRenderClient {
        int GetBuffer(uint numFramesRequested, out IntPtr data);
        int ReleaseBuffer(uint numFramesWritten, uint flags);
    }

    [ComImport, Guid("5CDF2C82-841E-4546-9722-0CF74078229A"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IAudioEndpointVolume {
        int RegisterControlChangeNotify(IntPtr notify);
        int UnregisterControlChangeNotify(IntPtr notify);
        int GetChannelCount(out uint channelCount);
        int SetMasterVolumeLevel(float levelDB, ref Guid eventContext);
        int SetMasterVolumeLevelScalar(float level, ref Guid eventContext);
        int GetMasterVolumeLevel(out float levelDB);
        int GetMasterVolumeLevelScalar(out float level);
        int SetChannelVolumeLevel(uint channelNumber, float levelDB, ref Guid eventContext);
        int SetChannelVolumeLevelScalar(uint channelNumber, float level, ref Guid eventContext);
        int GetChannelVolumeLevel(uint channelNumber, out float levelDB);
        int GetChannelVolumeLevelScalar(uint channelNumber, out float level);
        int SetMute([MarshalAs(UnmanagedType.Bool)] bool mute, ref Guid eventContext);
        int GetMute([MarshalAs(UnmanagedType.Bool)] out bool mute);
    }

    [StructLayout(LayoutKind.Sequential)]
    struct WaveFormatEx {
        public ushort FormatTag;
        public ushort Channels;
        public uint SamplesPerSec;
        public uint AvgBytesPerSec;
        public ushort BlockAlign;
        public ushort BitsPerSample;
        public ushort Size;
    }

    static class Program {
        const int CLSCTX_ALL = 23;
        const int AUDCLNT_SHAREMODE_SHARED = 0;
        const int AUDCLNT_STREAMFLAGS_LOOPBACK = 0x00020000;
        const uint AUDCLNT_BUFFERFLAGS_SILENT = 0x2;
        static readonly Guid IID_IAudioClient = new Guid("1CB9AD4C-DBFA-4c32-B178-C2F568A703B2");
        static readonly Guid IID_IAudioCaptureClient = new Guid("C8ADBD64-E71E-48a0-A4DE-185C395CD317");
        static readonly Guid IID_IAudioRenderClient = new Guid("F294ACFC-3146-4483-A7BF-ADDCA7C260E2");
        static readonly Guid IID_IAudioEndpointVolume = new Guid("5CDF2C82-841E-4546-9722-0CF74078229A");

        static void Check(int hr, string label) {
            if (hr < 0) throw new COMException(label + " failed: 0x" + hr.ToString("X8"), hr);
        }

        static void WriteWavHeader(BinaryWriter w, int sampleRate, short channels, uint dataBytes) {
            w.Seek(0, SeekOrigin.Begin);
            w.Write(new char[] { 'R', 'I', 'F', 'F' });
            w.Write((uint)(36 + dataBytes));
            w.Write(new char[] { 'W', 'A', 'V', 'E' });
            w.Write(new char[] { 'f', 'm', 't', ' ' });
            w.Write((uint)16);
            w.Write((ushort)1); // PCM s16le
            w.Write((ushort)channels);
            w.Write((uint)sampleRate);
            w.Write((uint)(sampleRate * channels * 2));
            w.Write((ushort)(channels * 2));
            w.Write((ushort)16);
            w.Write(new char[] { 'd', 'a', 't', 'a' });
            w.Write(dataBytes);
        }

        [MTAThread]
        static int Main(string[] args) {
            if (args.Length < 2) {
                Console.Error.WriteLine("usage: wasapi_loopback.exe <out.wav> <stop_file> [max_seconds]");
                return 2;
            }
            string outPath = args[0];
            string stopPath = args[1];
            double maxSec = args.Length >= 3 ? double.Parse(args[2]) : 1800.0;

            IMMDeviceEnumerator enumerator = (IMMDeviceEnumerator)new MMDeviceEnumeratorCom();
            IMMDevice device;
            Check(enumerator.GetDefaultAudioEndpoint(0, 0, out device), "GetDefaultAudioEndpoint");

            // Ensure the virtual endpoint is unmuted at 100% volume before recording.
            try {
                object volObj;
                Guid iidVol = IID_IAudioEndpointVolume;
                if (device.Activate(ref iidVol, CLSCTX_ALL, IntPtr.Zero, out volObj) == 0) {
                    IAudioEndpointVolume vol = (IAudioEndpointVolume)volObj;
                    Guid ctx = Guid.Empty;
                    vol.SetMute(false, ref ctx);
                    vol.SetMasterVolumeLevelScalar(1.0f, ref ctx);
                }
            } catch {}

            // Open a silent render client on the same endpoint so WASAPI loopback
            // continuously delivers timestamped silence even while no game audio plays.
            object renderObj;
            Guid iidClient = IID_IAudioClient;
            Check(device.Activate(ref iidClient, CLSCTX_ALL, IntPtr.Zero, out renderObj), "Activate render");
            IAudioClient renderClient = (IAudioClient)renderObj;
            IntPtr renderFmt;
            Check(renderClient.GetMixFormat(out renderFmt), "GetMixFormat render");
            Check(renderClient.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 1000000, 0, renderFmt, IntPtr.Zero), "Init render");
            uint renderBufFrames;
            Check(renderClient.GetBufferSize(out renderBufFrames), "GetBufferSize render");
            object renderSvcObj;
            Guid iidRender = IID_IAudioRenderClient;
            Check(renderClient.GetService(ref iidRender, out renderSvcObj), "GetService render");
            IAudioRenderClient renderSvc = (IAudioRenderClient)renderSvcObj;
            IntPtr silentPtr;
            Check(renderSvc.GetBuffer(renderBufFrames, out silentPtr), "GetBuffer silent");
            Check(renderSvc.ReleaseBuffer(renderBufFrames, AUDCLNT_BUFFERFLAGS_SILENT), "ReleaseBuffer silent");
            Check(renderClient.Start(), "Start render");

            object capObj;
            Check(device.Activate(ref iidClient, CLSCTX_ALL, IntPtr.Zero, out capObj), "Activate capture");
            IAudioClient capClient = (IAudioClient)capObj;
            IntPtr fmtPtr;
            Check(capClient.GetMixFormat(out fmtPtr), "GetMixFormat capture");
            WaveFormatEx fmt = (WaveFormatEx)Marshal.PtrToStructure(fmtPtr, typeof(WaveFormatEx));
            bool isFloat = (fmt.FormatTag == 3) || (fmt.FormatTag == 0xFFFE && fmt.BitsPerSample == 32);
            int channels = fmt.Channels;
            int outChannels = Math.Min(2, Math.Max(1, channels));
            int sampleRate = (int)fmt.SamplesPerSec;

            Check(capClient.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, 2000000, 0, fmtPtr, IntPtr.Zero), "Init capture");
            object capSvcObj;
            Guid iidCap = IID_IAudioCaptureClient;
            Check(capClient.GetService(ref iidCap, out capSvcObj), "GetService capture");
            IAudioCaptureClient capSvc = (IAudioCaptureClient)capSvcObj;
            Check(capClient.Start(), "Start capture");

            uint totalDataBytes = 0;
            DateTime deadline = DateTime.UtcNow.AddSeconds(maxSec);
            using (FileStream fs = new FileStream(outPath, FileMode.Create, FileAccess.Write, FileShare.Read))
            using (BinaryWriter bw = new BinaryWriter(fs)) {
                WriteWavHeader(bw, sampleRate, (short)outChannels, 0);
                byte[] scratch = new byte[65536];
                while (!File.Exists(stopPath) && DateTime.UtcNow < deadline) {
                    // Keep the silent keep-alive render buffer fed.
                    uint pad;
                    if (renderClient.GetCurrentPadding(out pad) == 0 && renderBufFrames > pad) {
                        uint avail = renderBufFrames - pad;
                        IntPtr p;
                        if (renderSvc.GetBuffer(avail, out p) == 0) {
                            renderSvc.ReleaseBuffer(avail, AUDCLNT_BUFFERFLAGS_SILENT);
                        }
                    }

                    uint packetFrames;
                    Check(capSvc.GetNextPacketSize(out packetFrames), "GetNextPacketSize");
                    if (packetFrames == 0) {
                        Thread.Sleep(5);
                        continue;
                    }
                    while (packetFrames > 0) {
                        IntPtr dataPtr;
                        uint numFrames, flags;
                        ulong devPos, qpcPos;
                        Check(capSvc.GetBuffer(out dataPtr, out numFrames, out flags, out devPos, out qpcPos), "GetBuffer capture");
                        int outBytes = (int)(numFrames * outChannels * 2);
                        if (scratch.Length < outBytes) scratch = new byte[outBytes];
                        if ((flags & AUDCLNT_BUFFERFLAGS_SILENT) != 0) {
                            Array.Clear(scratch, 0, outBytes);
                        } else if (isFloat) {
                            float[] floats = new float[numFrames * channels];
                            Marshal.Copy(dataPtr, floats, 0, floats.Length);
                            int o = 0;
                            for (int i = 0; i < numFrames; i++) {
                                for (int c = 0; c < outChannels; c++) {
                                    float v = floats[i * channels + c];
                                    if (v > 1.0f) v = 1.0f;
                                    else if (v < -1.0f) v = -1.0f;
                                    short s = (short)Math.Round(v * 32767.0f);
                                    scratch[o++] = (byte)(s & 0xFF);
                                    scratch[o++] = (byte)((s >> 8) & 0xFF);
                                }
                            }
                        } else if (fmt.BitsPerSample == 16) {
                            int srcBytes = (int)(numFrames * channels * 2);
                            if (outChannels == channels) {
                                Marshal.Copy(dataPtr, scratch, 0, srcBytes);
                            } else {
                                short[] pcm = new short[numFrames * channels];
                                Marshal.Copy(dataPtr, pcm, 0, pcm.Length);
                                int o = 0;
                                for (int i = 0; i < numFrames; i++) {
                                    for (int c = 0; c < outChannels; c++) {
                                        short s = pcm[i * channels + c];
                                        scratch[o++] = (byte)(s & 0xFF);
                                        scratch[o++] = (byte)((s >> 8) & 0xFF);
                                    }
                                }
                            }
                        } else {
                            Array.Clear(scratch, 0, outBytes);
                        }
                        bw.Write(scratch, 0, outBytes);
                        totalDataBytes += (uint)outBytes;
                        Check(capSvc.ReleaseBuffer(numFrames), "ReleaseBuffer capture");
                        Check(capSvc.GetNextPacketSize(out packetFrames), "GetNextPacketSize next");
                    }
                }
                capClient.Stop();
                renderClient.Stop();
                WriteWavHeader(bw, sampleRate, (short)outChannels, totalDataBytes);
                bw.Flush();
            }
            Marshal.FreeCoTaskMem(fmtPtr);
            Marshal.FreeCoTaskMem(renderFmt);
            return 0;
        }
    }
}
