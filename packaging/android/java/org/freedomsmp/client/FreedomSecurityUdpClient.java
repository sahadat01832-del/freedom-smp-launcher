package org.freedomsmp.client;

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
import javax.crypto.Mac;
import javax.crypto.spec.SecretKeySpec;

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
    public static final byte OP_ERROR = (byte) 0xFF;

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

    /**
     * Builds a signed FSMP v1 binary frame.
     * Throws IllegalArgumentException if UTF-8 payload exceeds MAX_PAYLOAD_BYTES (1150).
     */
    public static byte[] buildFrame(byte opCode, int reqId, String jsonPayload, String secret) {
        byte[] payload = (jsonPayload != null ? jsonPayload : "{}").getBytes(StandardCharsets.UTF_8);
        if (payload.length > MAX_PAYLOAD_BYTES) {
            throw new IllegalArgumentException(
                    "FSMP UDP payload exceeds max " + MAX_PAYLOAD_BYTES + " bytes: " + payload.length);
        }
        int bodyLen = HEADER_SIZE + payload.length;
        byte[] frame = new byte[bodyLen + HMAC_SIZE];
        System.arraycopy(MAGIC, 0, frame, 0, 4);
        frame[4] = VERSION;
        frame[5] = opCode;
        ByteBuffer.wrap(frame, 6, 4).order(ByteOrder.BIG_ENDIAN).putInt(reqId);
        frame[10] = (byte) ((payload.length >>> 8) & 0xFF);
        frame[11] = (byte) (payload.length & 0xFF);
        if (payload.length > 0) {
            System.arraycopy(payload, 0, frame, HEADER_SIZE, payload.length);
        }
        byte[] tag = computeHmac16(frame, 0, bodyLen, secret);
        System.arraycopy(tag, 0, frame, bodyLen, HMAC_SIZE);
        return frame;
    }

    /**
     * Parses and verifies an FSMP v1 reply frame using constant-time HMAC comparison.
     * Returns null if magic, version, reqId, length, opcode, or HMAC is invalid.
     */
    public static ParsedFrame parseAndVerifyReply(
            byte[] packet, int length, byte expectedRequestOp, int expectedReqId, String secret) {
        if (packet == null || length < HEADER_SIZE + HMAC_SIZE || length > MAX_FRAME_BYTES) {
            return null;
        }
        // 1. Magic "FSMP"
        if (packet[0] != MAGIC[0] || packet[1] != MAGIC[1]
                || packet[2] != MAGIC[2] || packet[3] != MAGIC[3]) {
            return null;
        }
        // 2. Version 0x01
        if (packet[4] != VERSION) {
            return null;
        }
        // 3. Reply opcode must be (requestOp | 0x80) or 0xFF (error)
        byte replyOp = packet[5];
        byte expectedReplyOp = (byte) (expectedRequestOp | 0x80);
        if (replyOp != expectedReplyOp && replyOp != OP_ERROR) {
            return null;
        }
        // 4. Exact reqId match
        int replyReqId = ByteBuffer.wrap(packet, 6, 4).order(ByteOrder.BIG_ENDIAN).getInt();
        if (replyReqId != expectedReqId) {
            return null;
        }
        // 5. Payload length bounds and exact frame size match
        int payloadLen = ((packet[10] & 0xFF) << 8) | (packet[11] & 0xFF);
        if (payloadLen > MAX_PAYLOAD_BYTES) {
            return null;
        }
        int bodyLen = HEADER_SIZE + payloadLen;
        if (length != bodyLen + HMAC_SIZE) {
            return null;
        }
        // 6. Constant-time 16-byte truncated HMAC-SHA256 verification
        byte[] expectedTag = computeHmac16(packet, 0, bodyLen, secret);
        byte[] receivedTag = Arrays.copyOfRange(packet, bodyLen, bodyLen + HMAC_SIZE);
        if (!MessageDigest.isEqual(expectedTag, receivedTag)) {
            return null;
        }
        String json = new String(packet, HEADER_SIZE, payloadLen, StandardCharsets.UTF_8);
        return new ParsedFrame(replyOp, replyReqId, json);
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
            address = InetAddress.getByName(host.trim());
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
