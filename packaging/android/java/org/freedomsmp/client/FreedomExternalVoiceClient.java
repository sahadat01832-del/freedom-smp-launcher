package org.freedomsmp.client;

import android.util.Log;
import java.net.DatagramPacket;
import java.net.DatagramSocket;
import java.net.InetAddress;
import java.net.Inet6Address;
import java.net.InetSocketAddress;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.Iterator;
import java.util.List;
import java.util.Map;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * Pure-Java cross-server isolated 3D/Team UDP voice client for external servers
 * (no server plugin required!). Connects to the shared Freedom Voice Relay using
 * additive `PKT_EXT_JOIN (0x70)` / `PKT_EXT_POS (0x72)` packets so every external
 * server lives strictly inside its own isolated `room = server_id` — zero mixing
 * with `freedom_smp` or any other server.
 *
 * Uses the exact same IMA-ADPCM 16 kHz / 320-sample (164 B frame) codec as
 * `pumpkin-voice-core/src/codec.rs`.
 */
public final class FreedomExternalVoiceClient {
    private static final String TAG = "FreedomExtVoice";
    private static final byte[] MAGIC = {'P', 'V', '0', '1'};
    private static final byte PKT_AUDIO_UP = 0x10;
    private static final byte PKT_AUDIO_DOWN = 0x11;
    private static final byte PKT_TEAM_SET = 0x20;
    private static final byte PKT_PING = 0x40;
    private static final byte PKT_ROSTER = 0x41;
    private static final byte PKT_EXT_JOIN = 0x70;
    private static final byte PKT_EXT_OK = 0x71;
    private static final byte PKT_EXT_POS = 0x72;
    private static final int FLAG_OPUS = 0x04;

    private static final int[] STEP_TABLE = {
        7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
        73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
        494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
        2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
        10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767
    };
    private static final int[] INDEX_TABLE = {-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8};

    public static final class RosterEntry {
        public final String name;
        public final int flags;
        public final String team;

        public RosterEntry(String name, int flags, String team) {
            this.name = name;
            this.flags = flags;
            this.team = team;
        }
    }

    private final AtomicBoolean running = new AtomicBoolean(false);
    private final AtomicBoolean connected = new AtomicBoolean(false);
    private final AtomicInteger seq = new AtomicInteger(1);
    private final AtomicInteger generation = new AtomicInteger(0);
    private volatile DatagramSocket socket;
    private volatile InetSocketAddress relayAddr;
    private volatile String activeRoom = "";
    private volatile String activeUser = "";
    private volatile List<RosterEntry> roster = new ArrayList<>();
    private volatile long lastPosSentMs = 0L;
    private volatile long lastPingSentMs = 0L;
    private volatile String statusText = "Idle";
    private final Object playLock = new Object();
    private final Object sendLock = new Object();
    private static final int PLC_MAX_FRAMES = 4; // 80 ms gentle fade-out for Playit UDP drops
    private static final int JITTER_PRIME_FRAMES = 3; // 60 ms initial cushion
    private static final long JITTER_PRIME_WAIT_MS = 65L;
    private static final int JITTER_MAX_FRAMES = 10; // 200 ms burst cap

    private static final class PeerTrack {
        final ArrayDeque<short[]> queue = new ArrayDeque<>();
        short[] lastFrame;
        int plcCount = 0;
        float pan = 0f;
        boolean primed = false;
        long lastRxMs = 0L;
    }
    private final HashMap<String, PeerTrack> peers = new HashMap<>();
    private final float[] mixL = new float[320];
    private final float[] mixR = new float[320];
    private final java.util.concurrent.ConcurrentHashMap<String, Boolean> peerMuted = new java.util.concurrent.ConcurrentHashMap<>();
    private final java.util.concurrent.ConcurrentHashMap<String, Float> peerVolume = new java.util.concurrent.ConcurrentHashMap<>();

    public void setPlayerAudio(String name, float volume, boolean muted) {
        if (name == null || name.trim().isEmpty()) return;
        String key = name.trim().toLowerCase(java.util.Locale.ROOT);
        peerMuted.put(key, muted);
        peerVolume.put(key, Math.max(0f, Math.min(2f, volume)));
    }

    private int encPred = 0;
    private int encIdx = 0;
    private Thread recvThread;

    public synchronized void connect(String host, int port, String roomId, String username,
                                     int dim, float x, float y, float z) {
        disconnect();
        if (roomId == null || roomId.isEmpty() || "freedom_smp".equals(roomId)) {
            statusText = "Invalid external room";
            return;
        }
        try {
            InetAddress resolved = resolveIpv4First(host);
            DatagramSocket sock = new DatagramSocket(0, InetAddress.getByName(
                    resolved instanceof Inet6Address ? "::" : "0.0.0.0"));
            InetSocketAddress addr = new InetSocketAddress(resolved, port);
            sock.setSoTimeout(500);
            this.socket = sock;
            this.relayAddr = addr;
            this.activeRoom = roomId;
            this.activeUser = username;
            this.running.set(true);
            this.connected.set(false);
            this.statusText = "Joining room " + roomId + "...";

            sendExtJoin(roomId, username, dim, x, y, z);
            final int myGen = generation.incrementAndGet();
            recvThread = new Thread(new Runnable() {
                @Override public void run() { recvLoop(myGen); }
            }, "freedom-ext-voice-rx");
            recvThread.setDaemon(true);
            recvThread.start();
            Log.i(TAG, "Isolated external voice started room=" + roomId + " user=" + username);
        } catch (Throwable t) {
            statusText = "Voice error: " + t.getMessage();
            disconnect();
        }
    }

    public synchronized void disconnect() {
        generation.incrementAndGet();
        running.set(false);
        connected.set(false);
        DatagramSocket s = socket;
        socket = null;
        if (s != null) {
            try { s.close(); } catch (Throwable ignored) {}
        }
        activeRoom = "";
        roster = new ArrayList<>();
        statusText = "Disconnected";
        synchronized (playLock) {
            peers.clear();
        }
    }

    private static InetAddress resolveIpv4First(String host) throws Exception {
        InetAddress[] all = InetAddress.getAllByName(host.trim());
        for (InetAddress a : all) {
            if (a instanceof java.net.Inet4Address) return a;
        }
        if (all.length == 0) throw new java.net.UnknownHostException(host);
        return all[0];
    }

    public boolean isRunning() { return running.get(); }
    public boolean isConnected() { return connected.get(); }
    public String getActiveRoom() { return activeRoom; }
    public String getStatusText() { return statusText; }
    public List<RosterEntry> getRoster() { return roster; }

    public void updatePosition(int dim, float x, float y, float z) {
        if (!running.get() || !connected.get()) return;
        long now = System.currentTimeMillis();
        if (now - lastPosSentMs < 200L) return;
        lastPosSentMs = now;
        ByteBuffer bb = ByteBuffer.allocate(5 + 13).order(ByteOrder.LITTLE_ENDIAN);
        bb.put(MAGIC).put(PKT_EXT_POS).put((byte) (dim & 0xFF)).putFloat(x).putFloat(y).putFloat(z);
        sendPacket(bb.array());
        if (now - lastPingSentMs >= 5000L) {
            lastPingSentMs = now;
            ByteBuffer ping = ByteBuffer.allocate(5);
            ping.put(MAGIC).put(PKT_PING);
            sendPacket(ping.array());
        }
    }

    public void setTeam(int mode, String teamName) {
        if (!running.get() || !connected.get()) return;
        byte[] tb = (teamName == null ? "" : teamName.trim()).getBytes(StandardCharsets.UTF_8);
        int tlen = Math.min(24, tb.length);
        ByteBuffer bb = ByteBuffer.allocate(5 + 2 + tlen);
        bb.put(MAGIC).put(PKT_TEAM_SET).put((byte) Math.max(0, Math.min(2, mode))).put((byte) tlen);
        bb.put(tb, 0, tlen);
        sendPacket(bb.array());
    }

    public void sendPcmFrame(short[] pcm320, int rangeMode) {
        if (!running.get() || !connected.get() || pcm320 == null || pcm320.length < 320) return;
        byte[] adpcm = encodeAdpcm(pcm320, 320);
        ByteBuffer bb = ByteBuffer.allocate(5 + 8 + adpcm.length).order(ByteOrder.LITTLE_ENDIAN);
        bb.put(MAGIC).put(PKT_AUDIO_UP);
        bb.putInt(seq.getAndIncrement());
        bb.put((byte) Math.max(0, Math.min(2, rangeMode)));
        bb.put((byte) 0);
        bb.putShort((short) adpcm.length);
        bb.put(adpcm);
        sendPacket(bb.array());
    }

    /** Mixes every active speaker into interleaved stereo 16 kHz PCM (640 shorts). */
    public boolean pollMixedStereo(short[] outStereo) {
        if (outStereo == null || outStereo.length < 2) return false;
        int frames = Math.min(outStereo.length / 2, mixL.length);
        boolean any = false;
        long now = System.currentTimeMillis();
        synchronized (playLock) {
            if (peers.isEmpty()) return false;
            for (int i = 0; i < frames; i++) {
                mixL[i] = 0f;
                mixR[i] = 0f;
            }
            Iterator<Map.Entry<String, PeerTrack>> it = peers.entrySet().iterator();
            while (it.hasNext()) {
                PeerTrack tr = it.next().getValue();
                short[] pcm;
                float plcScale = 1f;
                if (tr.queue.isEmpty()) {
                    if (tr.primed && tr.lastFrame != null && tr.plcCount < PLC_MAX_FRAMES && (now - tr.lastRxMs) <= 220L) {
                        tr.plcCount++;
                        pcm = tr.lastFrame;
                        plcScale = (float) Math.pow(0.76, tr.plcCount);
                    } else {
                        if (now - tr.lastRxMs > 400L) {
                            tr.primed = false;
                            tr.plcCount = 0;
                            tr.lastFrame = null;
                        }
                        if (now - tr.lastRxMs > 8000L) it.remove();
                        continue;
                    }
                } else {
                    // Prime a 60 ms jitter cushion once for Playit UDP jitter, then play
                    // queued frames smoothly without gaps. Reset only after > 400 ms pause.
                    if (!tr.primed) {
                        if (tr.queue.size() < JITTER_PRIME_FRAMES && (now - tr.lastRxMs) < JITTER_PRIME_WAIT_MS) continue;
                        tr.primed = true;
                    }
                    pcm = tr.queue.removeFirst();
                    tr.lastFrame = pcm;
                    tr.plcCount = 0;
                }
                float p = Math.max(-1f, Math.min(1f, tr.pan));
                float gl = (float) Math.sqrt((1.0 - p) * 0.5) * plcScale;
                float gr = (float) Math.sqrt((1.0 + p) * 0.5) * plcScale;
                int n = Math.min(frames, pcm.length);
                for (int i = 0; i < n; i++) {
                    float s = pcm[i] / 32768f;
                    mixL[i] += s * gl;
                    mixR[i] += s * gr;
                }
                any = true;
            }
        }
        if (!any) return false;
        for (int i = 0; i < frames; i++) {
            float l = Math.max(-1f, Math.min(1f, mixL[i]));
            float r = Math.max(-1f, Math.min(1f, mixR[i]));
            outStereo[i * 2] = (short) (l * 32767f);
            outStereo[i * 2 + 1] = (short) (r * 32767f);
        }
        for (int i = frames * 2; i < outStereo.length; i++) outStereo[i] = 0;
        return true;
    }

    private void sendExtJoin(String roomId, String username, int dim, float x, float y, float z) {
        byte[] rb = roomId.getBytes(StandardCharsets.UTF_8);
        byte[] nb = username.getBytes(StandardCharsets.UTF_8);
        int rlen = Math.min(48, rb.length);
        int nlen = Math.min(32, nb.length);
        ByteBuffer bb = ByteBuffer.allocate(5 + 1 + rlen + 1 + nlen + 13).order(ByteOrder.LITTLE_ENDIAN);
        bb.put(MAGIC).put(PKT_EXT_JOIN);
        bb.put((byte) rlen).put(rb, 0, rlen);
        bb.put((byte) nlen).put(nb, 0, nlen);
        bb.put((byte) (dim & 0xFF)).putFloat(x).putFloat(y).putFloat(z);
        sendPacket(bb.array());
    }

    private void sendPacket(byte[] data) {
        DatagramSocket s = socket;
        InetSocketAddress a = relayAddr;
        if (s == null || a == null || s.isClosed()) return;
        try {
            synchronized (sendLock) {
                s.send(new DatagramPacket(data, data.length, a));
            }
        } catch (Throwable ignored) {}
    }

    private void recvLoop(int myGen) {
        byte[] buf = new byte[1200];
        while (running.get() && generation.get() == myGen) {
            DatagramSocket s = socket;
            if (s == null || s.isClosed()) break;
            try {
                DatagramPacket pkt = new DatagramPacket(buf, buf.length);
                s.receive(pkt);
                if (generation.get() != myGen) break;
                int len = pkt.getLength();
                if (len < 5 || buf[0] != 'P' || buf[1] != 'V' || buf[2] != '0' || buf[3] != '1') continue;
                byte type = buf[4];
                if (type == PKT_EXT_OK) {
                    connected.set(true);
                    statusText = "Isolated Voice (" + activeRoom + ")";
                    Log.i(TAG, "EXT_OK room=" + activeRoom + " user=" + activeUser);
                } else if (type == PKT_ROSTER && len >= 6) {
                    parseRoster(buf, 5, len);
                } else if (type == PKT_AUDIO_DOWN && len > 15) {
                    handleAudioDown(buf, 5, len);
                }
            } catch (java.net.SocketTimeoutException ignored) {
                if (!connected.get() && running.get() && generation.get() == myGen) {
                    sendExtJoin(activeRoom, activeUser, 0, 0f, 64f, 0f);
                }
            } catch (Throwable t) {
                if (running.get() && generation.get() == myGen) {
                    Log.w(TAG, "rx error: " + t.getMessage());
                }
                break;
            }
        }
    }

    private void parseRoster(byte[] buf, int off, int len) {
        int count = buf[off++] & 0xFF;
        List<RosterEntry> out = new ArrayList<>();
        for (int i = 0; i < count && off < len; i++) {
            int nlen = buf[off++] & 0xFF;
            if (off + nlen + 2 > len) break;
            String name = new String(buf, off, nlen, StandardCharsets.UTF_8);
            off += nlen;
            int flags = buf[off++] & 0xFF;
            int tlen = buf[off++] & 0xFF;
            if (off + tlen > len) break;
            String team = new String(buf, off, tlen, StandardCharsets.UTF_8);
            off += tlen;
            out.add(new RosterEntry(name, flags, team));
        }
        this.roster = out;
    }

    private void handleAudioDown(byte[] buf, int off, int len) {
        // [u32 seq][u8 gain][i8 pan][u8 dist][u8 flags][u8 name_len][name][u16 payload_len][payload]
        if (off + 9 > len) return;
        int flags = buf[off + 7] & 0xFF;
        if ((flags & FLAG_OPUS) != 0) return; // Pure-Java path decodes legacy IMA-ADPCM only
        float gain = (buf[off + 4] & 0xFF) / 255.0f;
        float pan = Math.max(-1f, Math.min(1f, ((byte) buf[off + 5]) / 127f));
        int nlen = buf[off + 8] & 0xFF;
        if (off + 9 + nlen > len) return;
        String senderName = nlen > 0
                ? new String(buf, off + 9, nlen, StandardCharsets.UTF_8).trim().toLowerCase(java.util.Locale.ROOT)
                : "";
        if (!senderName.isEmpty()) {
            Boolean m = peerMuted.get(senderName);
            if (Boolean.TRUE.equals(m)) return;
            Float pv = peerVolume.get(senderName);
            if (pv != null) gain *= pv;
        }
        int pOff = off + 9 + nlen;
        if (pOff + 2 > len) return;
        int adpcmLen = (buf[pOff] & 0xFF) | ((buf[pOff + 1] & 0xFF) << 8);
        pOff += 2;
        if (adpcmLen < 4 || pOff + adpcmLen > len) return;
        short[] decoded = decodeAdpcm(buf, pOff, adpcmLen, gain);
        if (decoded != null) {
            String peerKey = senderName.isEmpty() ? "_" : senderName;
            synchronized (playLock) {
                PeerTrack tr = peers.get(peerKey);
                if (tr == null) {
                    tr = new PeerTrack();
                    peers.put(peerKey, tr);
                }
                tr.pan = pan;
                // ~200 ms max per peer; drop oldest frames on Playit network bursts.
                while (tr.queue.size() >= JITTER_MAX_FRAMES) tr.queue.removeFirst();
                tr.queue.addLast(decoded);
                tr.lastRxMs = System.currentTimeMillis();
            }
        }
    }

    private byte[] encodeAdpcm(short[] pcm, int count) {
        byte[] out = new byte[4 + (count + 1) / 2];
        int pred = Math.max(-32768, Math.min(32767, encPred));
        int idx = Math.max(0, Math.min(88, encIdx));
        out[0] = (byte) (pred & 0xFF);
        out[1] = (byte) ((pred >> 8) & 0xFF);
        out[2] = (byte) idx;
        out[3] = 0;
        int outPos = 4;
        boolean high = false;
        int cur = 0;
        for (int i = 0; i < count; i++) {
            int step = STEP_TABLE[encIdx];
            int diff = pcm[i] - encPred;
            int nibble = 0;
            if (diff < 0) { nibble = 8; diff = -diff; }
            int vpdiff = step >> 3;
            if (diff >= step) { nibble |= 4; diff -= step; vpdiff += step; }
            if (diff >= (step >> 1)) { nibble |= 2; diff -= step >> 1; vpdiff += step >> 1; }
            if (diff >= (step >> 2)) { nibble |= 1; vpdiff += step >> 2; }
            encPred += (nibble & 8) != 0 ? -vpdiff : vpdiff;
            if (encPred > 32767) encPred = 32767;
            if (encPred < -32768) encPred = -32768;
            encIdx += INDEX_TABLE[nibble];
            if (encIdx < 0) encIdx = 0;
            if (encIdx > 88) encIdx = 88;
            if (!high) {
                cur = nibble & 0x0F;
                high = true;
            } else {
                out[outPos++] = (byte) (cur | ((nibble & 0x0F) << 4));
                high = false;
            }
        }
        if (high && outPos < out.length) out[outPos] = (byte) cur;
        return out;
    }

    private static short[] decodeAdpcm(byte[] data, int off, int len, float gain) {
        if (len < 4) return null;
        int pred = (short) ((data[off] & 0xFF) | ((data[off + 1] & 0xFF) << 8));
        int idx = Math.max(0, Math.min(88, data[off + 2] & 0xFF));
        short[] out = new short[(len - 4) * 2];
        Arrays.fill(out, (short) 0);
        int pos = 0;
        for (int i = 4; i < len; i++) {
            int b = data[off + i] & 0xFF;
            for (int k = 0; k < 2; k++) {
                int nibble = (k == 0) ? (b & 0x0F) : ((b >> 4) & 0x0F);
                int step = STEP_TABLE[idx];
                int vpdiff = step >> 3;
                if ((nibble & 4) != 0) vpdiff += step;
                if ((nibble & 2) != 0) vpdiff += step >> 1;
                if ((nibble & 1) != 0) vpdiff += step >> 2;
                pred += (nibble & 8) != 0 ? -vpdiff : vpdiff;
                if (pred > 32767) pred = 32767;
                if (pred < -32768) pred = -32768;
                idx += INDEX_TABLE[nibble];
                if (idx < 0) idx = 0;
                if (idx > 88) idx = 88;
                out[pos++] = (short) Math.max(-32768, Math.min(32767, Math.round(pred * gain)));
            }
        }
        return out;
    }
}
