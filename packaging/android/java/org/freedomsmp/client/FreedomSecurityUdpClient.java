package org.freedomsmp.client;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.net.DatagramPacket;
import java.net.DatagramSocket;
import java.net.InetAddress;
import java.net.SocketTimeoutException;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.SecureRandom;
import java.util.Arrays;
import java.util.zip.GZIPInputStream;
import java.util.zip.GZIPOutputStream;
import javax.crypto.Mac;
import javax.crypto.spec.SecretKeySpec;
import org.json.JSONObject;

/**
 * Binary UDP "game-packet" transport (FSMP v1) for the Freedom SMP Security Hub API.
 * Designed for 24/7 reliability over Playit.gg UDP tunnels without HTTP/TCP resets.
 *
 * Frame layout (request & response):
 *   [0..3]       ASCII magic "FSMP" (0x46, 0x53, 0x4D, 0x50)
 *   [4]          Protocol version = 0x01
 *   [5]          OpCode (request: 0x01..0x06; reply: reqOp | 0x80, or 0xFF on error)
 *   [6..9]       4-byte big-endian reqId
 *   [10..11]     2-byte big-endian unsigned payload length (0..1150)
 *   [12..12+L-1] Compact UTF-8 JSON payload
 *   [12+L..+15]  16-byte truncated HMAC-SHA256 over bytes [0..12+L-1]
 */
public final class FreedomSecurityUdpClient {
    public static final byte[] MAGIC = new byte[] { 0x46, 0x53, 0x4D, 0x50 }; // "FSMP"
    public static final byte VERSION = 0x01;

    public static final byte OP_PING = 0x01;
    public static final byte OP_CHECKIN = 0x02;
    public static final byte OP_ACTIVITY = 0x03;
    public static final byte OP_TAMPER = 0x04;
    public static final byte OP_STATUS = 0x05;
    public static final byte OP_PLAYTIME = 0x06;
    public static final byte OP_API_PROXY = 0x07;
    public static final byte OP_ERROR = (byte) 0xFF;

    public static final int PROXY_SUB_REQ_CHUNK = 0x01;
    public static final int PROXY_SUB_RESP_CHUNK = 0x02;
    public static final int PROXY_SUB_REQ_RESEND = 0x03;
    public static final int PROXY_SUB_REQ_ACK = 0x04;
    public static final int PROXY_FLAG_GZIP = 0x01;
    public static final int PROXY_CHUNK_HEADER_LEN = 10;
    public static final int PROXY_MAX_CHUNK_DATA = 1150 - PROXY_CHUNK_HEADER_LEN;
    public static final int PROXY_MAX_CHUNKS = 128;
    public static final int PROXY_MAX_COMPRESSED_BYTES = 131_072;
    public static final int PROXY_MAX_RAW_BYTES = 262_144;

    public static final class ApiResponse {
        public final int status;
        public final String body;

        public ApiResponse(int status, String body) {
            this.status = status;
            this.body = body != null ? body : "";
        }
    }

    public static final int HEADER_SIZE = 12;
    public static final int HMAC_SIZE = 16;
    public static final int MAX_PAYLOAD_BYTES = 1150;
    public static final int MAX_FRAME_BYTES = HEADER_SIZE + MAX_PAYLOAD_BYTES + HMAC_SIZE;
    public static final int MAX_ATTEMPTS = 3;
    public static final int SOCKET_TIMEOUT_MS = 1200;

    private static final SecureRandom RNG = new SecureRandom();

    public static final class UdpEndpoint {
        public final String host;
        public final int port;

        public UdpEndpoint(String host, int port) {
            this.host = host;
            this.port = port;
        }
    }

    public static final class ParsedFrame {
        public final byte opCode;
        public final int reqId;
        public final String jsonPayload;

        public ParsedFrame(byte opCode, int reqId, String jsonPayload) {
            this.opCode = opCode;
            this.reqId = reqId;
            this.jsonPayload = jsonPayload;
        }
    }

    private FreedomSecurityUdpClient() {}

    /** Resolves a host and prefers IPv4 (Playit UDP tunnels are IPv4-only on some networks). */
    private static InetAddress resolveIpv4First(String host) throws IOException {
        InetAddress[] all = InetAddress.getAllByName(host.trim());
        for (InetAddress a : all) {
            if (a instanceof java.net.Inet4Address) return a;
        }
        if (all.length == 0) throw new java.net.UnknownHostException(host);
        return all[0];
    }

    /**
     * Parses a "udp://host:port" URL into host and port, or returns null if invalid.
     */
    public static UdpEndpoint parseUdpUrl(String url) {
        if (url == null) return null;
        String trimmed = url.trim();
        if (!trimmed.regionMatches(true, 0, "udp://", 0, 6)) return null;
        String rest = trimmed.substring(6);
        int slash = rest.indexOf('/');
        if (slash >= 0) rest = rest.substring(0, slash);
        int colon = rest.lastIndexOf(':');
        if (colon <= 0 || colon >= rest.length() - 1) return null;
        String host = rest.substring(0, colon).trim();
        if (host.startsWith("[") && host.endsWith("]") && host.length() > 2) {
            host = host.substring(1, host.length() - 1);
        }
        if (host.isEmpty()) return null;
        try {
            int port = Integer.parseInt(rest.substring(colon + 1).trim());
            if (port <= 0 || port > 65535) return null;
            return new UdpEndpoint(host, port);
        } catch (NumberFormatException ignored) {
            return null;
        }
    }

    public static final class ParsedBinaryFrame {
        public final byte opCode;
        public final int reqId;
        public final byte[] payload;

        public ParsedBinaryFrame(byte opCode, int reqId, byte[] payload) {
            this.opCode = opCode;
            this.reqId = reqId;
            this.payload = payload;
        }
    }

    /**
     * Builds a signed FSMP v1 binary frame from raw payload bytes.
     */
    public static byte[] buildBinaryFrame(byte opCode, int reqId, byte[] payload, String secret) {
        byte[] data = payload != null ? payload : new byte[0];
        if (data.length > MAX_PAYLOAD_BYTES) {
            throw new IllegalArgumentException(
                    "FSMP UDP payload exceeds max " + MAX_PAYLOAD_BYTES + " bytes: " + data.length);
        }
        int bodyLen = HEADER_SIZE + data.length;
        byte[] frame = new byte[bodyLen + HMAC_SIZE];
        System.arraycopy(MAGIC, 0, frame, 0, 4);
        frame[4] = VERSION;
        frame[5] = opCode;
        ByteBuffer.wrap(frame, 6, 4).order(ByteOrder.BIG_ENDIAN).putInt(reqId);
        frame[10] = (byte) ((data.length >>> 8) & 0xFF);
        frame[11] = (byte) (data.length & 0xFF);
        if (data.length > 0) {
            System.arraycopy(data, 0, frame, HEADER_SIZE, data.length);
        }
        byte[] tag = computeHmac16(frame, 0, bodyLen, secret);
        System.arraycopy(tag, 0, frame, bodyLen, HMAC_SIZE);
        return frame;
    }

    /**
     * Builds a signed FSMP v1 binary frame.
     * Throws IllegalArgumentException if UTF-8 payload exceeds MAX_PAYLOAD_BYTES (1150).
     */
    public static byte[] buildFrame(byte opCode, int reqId, String jsonPayload, String secret) {
        byte[] payload = (jsonPayload != null ? jsonPayload : "{}").getBytes(StandardCharsets.UTF_8);
        return buildBinaryFrame(opCode, reqId, payload, secret);
    }

    /**
     * Parses and verifies an FSMP v1 binary reply frame using constant-time HMAC comparison.
     */
    public static ParsedBinaryFrame parseAndVerifyBinaryReply(
            byte[] packet, int length, byte expectedRequestOp, int expectedReqId, String secret) {
        if (packet == null || length < HEADER_SIZE + HMAC_SIZE || length > MAX_FRAME_BYTES) {
            return null;
        }
        if (packet[0] != MAGIC[0] || packet[1] != MAGIC[1]
                || packet[2] != MAGIC[2] || packet[3] != MAGIC[3]) {
            return null;
        }
        if (packet[4] != VERSION) {
            return null;
        }
        byte replyOp = packet[5];
        byte expectedReplyOp = (byte) (expectedRequestOp | 0x80);
        if (replyOp != expectedReplyOp && replyOp != OP_ERROR) {
            return null;
        }
        int replyReqId = ByteBuffer.wrap(packet, 6, 4).order(ByteOrder.BIG_ENDIAN).getInt();
        if (replyReqId != expectedReqId) {
            return null;
        }
        int payloadLen = ((packet[10] & 0xFF) << 8) | (packet[11] & 0xFF);
        if (payloadLen > MAX_PAYLOAD_BYTES) {
            return null;
        }
        int bodyLen = HEADER_SIZE + payloadLen;
        if (length != bodyLen + HMAC_SIZE) {
            return null;
        }
        byte[] expectedTag = computeHmac16(packet, 0, bodyLen, secret);
        byte[] receivedTag = Arrays.copyOfRange(packet, bodyLen, bodyLen + HMAC_SIZE);
        if (!MessageDigest.isEqual(expectedTag, receivedTag)) {
            return null;
        }
        byte[] payload = Arrays.copyOfRange(packet, HEADER_SIZE, HEADER_SIZE + payloadLen);
        return new ParsedBinaryFrame(replyOp, replyReqId, payload);
    }

    /**
     * Parses and verifies an FSMP v1 reply frame using constant-time HMAC comparison.
     * Returns null if magic, version, reqId, length, opcode, or HMAC is invalid.
     */
    public static ParsedFrame parseAndVerifyReply(
            byte[] packet, int length, byte expectedRequestOp, int expectedReqId, String secret) {
        ParsedBinaryFrame bin = parseAndVerifyBinaryReply(packet, length, expectedRequestOp, expectedReqId, secret);
        if (bin == null) return null;
        String json = new String(bin.payload, StandardCharsets.UTF_8);
        return new ParsedFrame(bin.opCode, bin.reqId, json);
    }

    /**
     * Sends a signed FSMP v1 UDP request off the UI thread with up to 3 attempts (1200ms timeout each).
     * Returns the verified reply JSON string, or null if all attempts fail or server returns 0xFF error.
     */
    public static String sendAndReceive(
            String host, int port, byte opCode, String compactJson, String secret) {
        if (host == null || host.trim().isEmpty() || port <= 0 || port > 65535) {
            return null;
        }
        int reqId = RNG.nextInt();
        byte[] requestFrame;
        try {
            requestFrame = buildFrame(opCode, reqId, compactJson, secret);
        } catch (Throwable err) {
            return null;
        }

        InetAddress address;
        try {
            address = resolveIpv4First(host);
        } catch (Throwable err) {
            return null;
        }

        try (DatagramSocket socket = new DatagramSocket()) {
            byte[] recvBuf = new byte[MAX_FRAME_BYTES + 64];
            for (int attempt = 0; attempt < MAX_ATTEMPTS; attempt++) {
                DatagramPacket sendPkt = new DatagramPacket(
                        requestFrame, requestFrame.length, address, port);
                socket.send(sendPkt);

                long deadlineMs = System.currentTimeMillis() + SOCKET_TIMEOUT_MS;
                while (true) {
                    long remainingMs = deadlineMs - System.currentTimeMillis();
                    if (remainingMs <= 0L) break;
                    socket.setSoTimeout((int) remainingMs);
                    DatagramPacket recvPkt = new DatagramPacket(recvBuf, recvBuf.length);
                    try {
                        socket.receive(recvPkt);
                    } catch (SocketTimeoutException timeout) {
                        break;
                    }
                    ParsedFrame parsed = parseAndVerifyReply(
                            recvPkt.getData(), recvPkt.getLength(), opCode, reqId, secret);
                    if (parsed == null) {
                        // Invalid, spoofed, or mismatched packet: discard and keep waiting
                        continue;
                    }
                    if (parsed.opCode == OP_ERROR) {
                        return null;
                    }
                    return parsed.jsonPayload;
                }
            }
        } catch (IOException ignored) {
            return null;
        }
        return null;
    }

    /**
     * Sends a chunked, optionally gzip-compressed HTTP-style API request over the signed
     * FSMP v1 UDP tunnel (OP_API_PROXY = 0x07). Supports payloads up to 128 KB compressed
     * (256 KB uncompressed) with per-chunk upload ACKs and selective response resend pulls.
     */
    public static ApiResponse apiProxy(
            String host,
            int port,
            String method,
            String path,
            String query,
            String body,
            String secret) {
        return apiProxy(host, port, method, path, query, body, secret, 4500);
    }

    public static ApiResponse apiProxy(
            String host,
            int port,
            String method,
            String path,
            String query,
            String body,
            String secret,
            int timeoutMs) {
        if (host == null || host.trim().isEmpty() || port <= 0 || port > 65535 || path == null || path.isEmpty()) {
            return null;
        }
        byte[] rawEnvelope;
        try {
            JSONObject env = new JSONObject();
            env.put("m", method != null ? method.trim().toUpperCase(java.util.Locale.ROOT) : "GET");
            env.put("p", path);
            env.put("q", query != null ? query : "");
            env.put("b", body != null ? body : "");
            rawEnvelope = env.toString().getBytes(StandardCharsets.UTF_8);
        } catch (Throwable t) {
            return null;
        }
        if (rawEnvelope.length > PROXY_MAX_RAW_BYTES) return null;

        byte[] gz = null;
        if (rawEnvelope.length > 200) {
            try { gz = gzipBytes(rawEnvelope); } catch (Throwable ignored) {}
        }
        boolean useGz = gz != null && gz.length < rawEnvelope.length;
        byte[] payload = useGz ? gz : rawEnvelope;
        if (payload.length > PROXY_MAX_COMPRESSED_BYTES) return null;
        int chunkTotal = (payload.length + PROXY_MAX_CHUNK_DATA - 1) / PROXY_MAX_CHUNK_DATA;
        if (chunkTotal <= 0 || chunkTotal > PROXY_MAX_CHUNKS) return null;

        int reqId = RNG.nextInt();
        int flags = useGz ? PROXY_FLAG_GZIP : 0;
        byte[][] reqFrames = new byte[chunkTotal][];
        for (int i = 0; i < chunkTotal; i++) {
            int start = i * PROXY_MAX_CHUNK_DATA;
            int len = Math.min(PROXY_MAX_CHUNK_DATA, payload.length - start);
            byte[] p = new byte[PROXY_CHUNK_HEADER_LEN + len];
            p[0] = (byte) PROXY_SUB_REQ_CHUNK;
            p[1] = (byte) flags;
            p[2] = (byte) ((i >>> 8) & 0xFF);
            p[3] = (byte) (i & 0xFF);
            p[4] = (byte) ((chunkTotal >>> 8) & 0xFF);
            p[5] = (byte) (chunkTotal & 0xFF);
            p[6] = (byte) ((payload.length >>> 24) & 0xFF);
            p[7] = (byte) ((payload.length >>> 16) & 0xFF);
            p[8] = (byte) ((payload.length >>> 8) & 0xFF);
            p[9] = (byte) (payload.length & 0xFF);
            System.arraycopy(payload, start, p, PROXY_CHUNK_HEADER_LEN, len);
            reqFrames[i] = buildBinaryFrame(OP_API_PROXY, reqId, p, secret);
        }

        InetAddress address;
        try {
            address = resolveIpv4First(host);
        } catch (Throwable err) {
            return null;
        }

        byte[][] respChunks = null;
        int respChunkTotal = -1;
        int respTotalLen = -1;
        int respFlags = 0;
        int respReceived = 0;
        boolean[] acked = new boolean[chunkTotal];

        int overallTimeoutMs = Math.max(2500, Math.min(20_000, timeoutMs));
        long overallDeadline = System.currentTimeMillis() + overallTimeoutMs;
        try (DatagramSocket socket = new DatagramSocket()) {
            socket.setReceiveBufferSize(128 * 1024);
            byte[] recvBuf = new byte[MAX_FRAME_BYTES + 64];

            // Upload request chunks (per-chunk ACK + exponential backoff retry for multi-chunk requests like skins).
            if (chunkTotal > 1) {
                for (int i = 0; i < chunkTotal; i++) {
                    if (System.currentTimeMillis() >= overallDeadline) return null;
                    boolean chunkDone = acked[i] || respChunkTotal > 0;
                    for (int attempt = 0; attempt < MAX_ATTEMPTS && !chunkDone; attempt++) {
                        long now = System.currentTimeMillis();
                        if (now >= overallDeadline) return null;
                        socket.send(new DatagramPacket(reqFrames[i], reqFrames[i].length, address, port));
                        long waitMs = Math.min(450L << Math.min(attempt, 2), Math.max(200L, overallDeadline - now));
                        long deadline = now + waitMs;
                        while (true) {
                            long rem = deadline - System.currentTimeMillis();
                            if (rem <= 0L) break;
                            socket.setSoTimeout((int) rem);
                            DatagramPacket rp = new DatagramPacket(recvBuf, recvBuf.length);
                            try {
                                socket.receive(rp);
                            } catch (SocketTimeoutException te) {
                                break;
                            }
                            ParsedBinaryFrame bf = parseAndVerifyBinaryReply(
                                    rp.getData(), rp.getLength(), OP_API_PROXY, reqId, secret);
                            if (bf == null || bf.payload.length < 2) continue;
                            if (bf.opCode == OP_ERROR) return null;
                            int sub = bf.payload[0] & 0xFF;
                            if (sub == PROXY_SUB_REQ_ACK && bf.payload.length >= 6) {
                                int aIdx = ((bf.payload[2] & 0xFF) << 8) | (bf.payload[3] & 0xFF);
                                if (aIdx >= 0 && aIdx < chunkTotal) acked[aIdx] = true;
                                if (aIdx == i) { chunkDone = true; break; }
                            } else if (sub == PROXY_SUB_RESP_CHUNK && bf.payload.length > PROXY_CHUNK_HEADER_LEN) {
                                int ct = ((bf.payload[4] & 0xFF) << 8) | (bf.payload[5] & 0xFF);
                                int tl = ((bf.payload[6] & 0xFF) << 24)
                                        | ((bf.payload[7] & 0xFF) << 16)
                                        | ((bf.payload[8] & 0xFF) << 8)
                                        | (bf.payload[9] & 0xFF);
                                int ci = ((bf.payload[2] & 0xFF) << 8) | (bf.payload[3] & 0xFF);
                                if (ct > 0 && ct <= PROXY_MAX_CHUNKS && tl > 0 && tl <= PROXY_MAX_COMPRESSED_BYTES && ci < ct) {
                                    if (respChunks == null) {
                                        respChunks = new byte[ct][];
                                        respChunkTotal = ct;
                                        respTotalLen = tl;
                                        respFlags = bf.payload[1] & 0xFF;
                                    }
                                    if (respChunks[ci] == null && ct == respChunkTotal && tl == respTotalLen) {
                                        respChunks[ci] = Arrays.copyOfRange(bf.payload, PROXY_CHUNK_HEADER_LEN, bf.payload.length);
                                        respReceived++;
                                    }
                                    chunkDone = true;
                                    break;
                                }
                            }
                        }
                    }
                    if (!chunkDone) return null;
                    if (respChunkTotal > 0 && respReceived >= respChunkTotal) break;
                }
            } else {
                socket.send(new DatagramPacket(reqFrames[0], reqFrames[0].length, address, port));
            }

            // Receive all response chunks with selective resend pulls (up to 4 rounds).
            for (int round = 0; round < 4 && (respChunkTotal <= 0 || respReceived < respChunkTotal); round++) {
                if (System.currentTimeMillis() >= overallDeadline) break;
                if (round > 0) {
                    if (respChunkTotal <= 0) {
                        for (int i = 0; i < reqFrames.length; i++) {
                            if (acked[i]) continue;
                            byte[] rf = reqFrames[i];
                            socket.send(new DatagramPacket(rf, rf.length, address, port));
                            if (reqFrames.length > 1) {
                                try { Thread.sleep(4L); } catch (InterruptedException ie) { Thread.currentThread().interrupt(); return null; }
                            }
                        }
                    } else {
                        int missing = 0;
                        for (int i = 0; i < respChunkTotal && missing < 64; i++) {
                            if (respChunks[i] == null) missing++;
                        }
                        if (missing > 0) {
                            byte[] pull = new byte[2 + missing * 2];
                            pull[0] = (byte) PROXY_SUB_REQ_RESEND;
                            pull[1] = (byte) missing;
                            int wp = 2;
                            for (int i = 0; i < respChunkTotal && wp < pull.length; i++) {
                                if (respChunks[i] == null) {
                                    pull[wp++] = (byte) ((i >>> 8) & 0xFF);
                                    pull[wp++] = (byte) (i & 0xFF);
                                }
                            }
                            byte[] pullFrame = buildBinaryFrame(OP_API_PROXY, reqId, pull, secret);
                            socket.send(new DatagramPacket(pullFrame, pullFrame.length, address, port));
                        }
                    }
                }
                long remBudget = Math.max(100L, overallDeadline - System.currentTimeMillis());
                long idleMs = Math.min(remBudget, (respChunkTotal <= 0) ? (850L + round * 250L) : 500L);
                long deadline = System.currentTimeMillis() + idleMs;
                while (respChunkTotal <= 0 || respReceived < respChunkTotal) {
                    long rem = deadline - System.currentTimeMillis();
                    if (rem <= 0L) break;
                    socket.setSoTimeout((int) rem);
                    DatagramPacket rp = new DatagramPacket(recvBuf, recvBuf.length);
                    try {
                        socket.receive(rp);
                    } catch (SocketTimeoutException te) {
                        break;
                    }
                    ParsedBinaryFrame bf = parseAndVerifyBinaryReply(
                            rp.getData(), rp.getLength(), OP_API_PROXY, reqId, secret);
                    if (bf == null || bf.payload.length < 2) continue;
                    if (bf.opCode == OP_ERROR) return null;
                    if ((bf.payload[0] & 0xFF) != PROXY_SUB_RESP_CHUNK || bf.payload.length <= PROXY_CHUNK_HEADER_LEN) {
                        continue;
                    }
                    int ct = ((bf.payload[4] & 0xFF) << 8) | (bf.payload[5] & 0xFF);
                    int tl = ((bf.payload[6] & 0xFF) << 24)
                            | ((bf.payload[7] & 0xFF) << 16)
                            | ((bf.payload[8] & 0xFF) << 8)
                            | (bf.payload[9] & 0xFF);
                    int ci = ((bf.payload[2] & 0xFF) << 8) | (bf.payload[3] & 0xFF);
                    if (ct <= 0 || ct > PROXY_MAX_CHUNKS || tl <= 0 || tl > PROXY_MAX_COMPRESSED_BYTES || ci >= ct) {
                        continue;
                    }
                    if (respChunks == null) {
                        respChunks = new byte[ct][];
                        respChunkTotal = ct;
                        respTotalLen = tl;
                        respFlags = bf.payload[1] & 0xFF;
                    }
                    if (ct == respChunkTotal && tl == respTotalLen && respChunks[ci] == null) {
                        respChunks[ci] = Arrays.copyOfRange(bf.payload, PROXY_CHUNK_HEADER_LEN, bf.payload.length);
                        respReceived++;
                        deadline = System.currentTimeMillis() + 500L;
                    }
                }
            }
        } catch (Throwable ignored) {
            return null;
        }

        if (respChunks == null || respReceived < respChunkTotal || respTotalLen <= 0) {
            return null;
        }
        byte[] joined = new byte[respTotalLen];
        int pos = 0;
        for (int i = 0; i < respChunkTotal; i++) {
            byte[] part = respChunks[i];
            if (part == null || pos + part.length > joined.length) return null;
            System.arraycopy(part, 0, joined, pos, part.length);
            pos += part.length;
        }
        if (pos != respTotalLen) return null;

        try {
            byte[] plain = ((respFlags & PROXY_FLAG_GZIP) != 0)
                    ? gunzipBounded(joined, PROXY_MAX_RAW_BYTES)
                    : joined;
            JSONObject obj = new JSONObject(new String(plain, StandardCharsets.UTF_8));
            return new ApiResponse(obj.optInt("s", 200), obj.optString("b", ""));
        } catch (Throwable ignored) {
            return null;
        }
    }

    private static byte[] gzipBytes(byte[] raw) throws IOException {
        ByteArrayOutputStream bos = new ByteArrayOutputStream();
        try (GZIPOutputStream gz = new GZIPOutputStream(bos)) {
            gz.write(raw);
        }
        return bos.toByteArray();
    }

    private static byte[] gunzipBounded(byte[] compressed, int maxBytes) throws IOException {
        try (GZIPInputStream gz = new GZIPInputStream(new ByteArrayInputStream(compressed))) {
            ByteArrayOutputStream bos = new ByteArrayOutputStream();
            byte[] buf = new byte[4096];
            int total = 0;
            int n;
            while ((n = gz.read(buf)) > 0) {
                total += n;
                if (total > maxBytes) throw new IOException("Gzip output exceeds limit");
                bos.write(buf, 0, n);
            }
            return bos.toByteArray();
        }
    }

    public static byte[] computeHmac16(byte[] data, int offset, int length, String secret) {
        try {
            Mac mac = Mac.getInstance("HmacSHA256");
            byte[] keyBytes = (secret != null ? secret : "").getBytes(StandardCharsets.UTF_8);
            mac.init(new SecretKeySpec(keyBytes, "HmacSHA256"));
            mac.update(data, offset, length);
            byte[] full = mac.doFinal();
            return Arrays.copyOf(full, HMAC_SIZE);
        } catch (Throwable err) {
            throw new IllegalStateException("HmacSHA256 unavailable", err);
        }
    }
}
