package org.pumpkinvoice.app;

import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.locks.ReentrantReadWriteLock;

public final class NativeVoiceEngine {
    static {
        System.loadLibrary("pumpkin_voice");
    }

    public static final int FLAG_MEGAPHONE = 1;
    public static final int FLAG_TEAM = 2;

    public static final int ROSTER_FLAG_ADMIN = 1;
    public static final int ROSTER_FLAG_SERVER_MUTED = 2;
    public static final int ROSTER_FLAG_SPEAKING = 4;
    public static final int ROSTER_FLAG_LEADER = 8;
    public static final int ROSTER_FLAG_COLEADER = 16;

    public static final int TEAM_ACT_LEAVE = 1;
    public static final int TEAM_ACT_KICK = 2;
    public static final int TEAM_ACT_PROMOTE = 3;
    public static final int TEAM_ACT_DEMOTE = 4;
    public static final int TEAM_ACT_TRANSFER = 5;
    public static final int TEAM_ACT_DISBAND = 6;

    public static final int ADMIN_MUTE = 1;
    public static final int ADMIN_UNMUTE = 2;
    public static final int ADMIN_MUTE_ALL_ON = 3;
    public static final int ADMIN_MUTE_ALL_OFF = 4;

    public static final class SpeakerInfo {
        public final String name;
        public final int distance;
        public final int flags;
        public final boolean speaking;
        public final int volumePct;
        public final boolean localMuted;

        public SpeakerInfo(String name, int distance, int flags, boolean speaking, int volumePct, boolean localMuted) {
            this.name = name;
            this.distance = distance;
            this.flags = flags;
            this.speaking = speaking;
            this.volumePct = volumePct;
            this.localMuted = localMuted;
        }
    }

    public static final class OnlinePlayer {
        public final String name;
        public final int flags;
        public final String team;
        public final int volumePct;
        public final boolean localMuted;

        public OnlinePlayer(String name, int flags, String team, int volumePct, boolean localMuted) {
            this.name = name;
            this.flags = flags;
            this.team = team;
            this.volumePct = volumePct;
            this.localMuted = localMuted;
        }
    }

    public static final class ShopItem {
        public final int id;
        public final String itemKey;
        public final String displayName;
        public final String category;
        public final int qty;
        public final long price;
        public final long sellPrice;

        public ShopItem(int id, String itemKey, String displayName, String category, int qty, long price, long sellPrice) {
            this.id = id;
            this.itemKey = itemKey;
            this.displayName = displayName;
            this.category = category;
            this.qty = qty;
            this.price = price;
            this.sellPrice = sellPrice;
        }
    }

    public static final class TeamInvite {
        public final String from;
        public final String team;

        public TeamInvite(String from, String team) {
            this.from = from;
            this.team = team;
        }
    }

    public static final class EngineState {
        public boolean connected;
        public boolean isAdmin;
        public boolean muteAll;
        public boolean serverMuted;
        public int rttMs;
        public String tokenHex = "";
        public String lastError = "";
        public int teamMode = 0;
        public String teamName = "";
        public String teamNotice = "";
        public String username = "";
        public final List<SpeakerInfo> speakers = new ArrayList<>();
        public final List<OnlinePlayer> onlinePlayers = new ArrayList<>();
        public final List<TeamInvite> invites = new ArrayList<>();
        // Shop & economy (v1.7.0): populated only after PKT_SHOP_SYNC_REQ.
        public long shopBalance = 0;
        public int shopPage = 0;
        public int shopTotalPages = 0;
        public boolean shopBuying = false;
        public final List<ShopItem> shopItems = new ArrayList<>();
        public boolean shopResultOk = false;
        public long shopResultBalance = 0;
        public String shopResult = "";
    }

    private volatile long handle;
    private final ReentrantReadWriteLock rwLock = new ReentrantReadWriteLock();

    public NativeVoiceEngine() {
        this.handle = nativeCreate();
    }

    public void close() {
        rwLock.writeLock().lock();
        try {
            long h = handle;
            if (h != 0) {
                handle = 0;
                nativeDestroy(h);
            }
        } finally {
            rwLock.writeLock().unlock();
        }
    }

    public String pair(String host, int port, String username, String code) {
        rwLock.readLock().lock();
        try {
            long h = handle;
            return h == 0 ? "ERR:Closed" : nativePair(h, host, port, username, code);
        } finally {
            rwLock.readLock().unlock();
        }
    }

    public String connectToken(String host, int port, String username, String tokenHex) {
        rwLock.readLock().lock();
        try {
            long h = handle;
            return h == 0 ? "ERR:Closed" : nativeConnectToken(h, host, port, username, tokenHex);
        } finally {
            rwLock.readLock().unlock();
        }
    }

    public void disconnect() {
        rwLock.readLock().lock();
        try {
            long h = handle;
            if (h != 0) nativeDisconnect(h);
        } finally {
            rwLock.readLock().unlock();
        }
    }

    public void setRange(int range) {
        rwLock.readLock().lock();
        try {
            long h = handle;
            if (h != 0) nativeSetRange(h, range);
        } finally {
            rwLock.readLock().unlock();
        }
    }

    public void setNoiseGate(float threshold) {
        rwLock.readLock().lock();
        try {
            long h = handle;
            if (h != 0) nativeSetNoiseGate(h, threshold);
        } finally {
            rwLock.readLock().unlock();
        }
    }

    public void setNoiseCancel(boolean enabled) {
        rwLock.readLock().lock();
        try {
            long h = handle;
            if (h == 0) return;
            try {
                nativeSetNoiseCancel(h, enabled);
            } catch (UnsatisfiedLinkError ignored) {
                // Older prebuilt .so without the denoiser symbol: keep app running.
            }
        } finally {
            rwLock.readLock().unlock();
        }
    }

    public void setDeafen(boolean deafened) {
        rwLock.readLock().lock();
        try {
            long h = handle;
            if (h != 0) nativeSetDeafen(h, deafened);
        } finally {
            rwLock.readLock().unlock();
        }
    }

    public void setMegaphone(boolean enabled) {
        rwLock.readLock().lock();
        try {
            long h = handle;
            if (h != 0) nativeSetMegaphone(h, enabled);
        } finally {
            rwLock.readLock().unlock();
        }
    }

    public void setTeam(int mode, String teamName) {
        rwLock.readLock().lock();
        try {
            long h = handle;
            if (h != 0) nativeSetTeam(h, mode, teamName == null ? "" : teamName);
        } finally {
            rwLock.readLock().unlock();
        }
    }

    public void sendTeamInvite(String target, String teamName) {
        rwLock.readLock().lock();
        try {
            long h = handle;
            if (h != 0) nativeSendTeamInvite(h, target == null ? "" : target, teamName == null ? "" : teamName);
        } finally {
            rwLock.readLock().unlock();
        }
    }

    public void respondTeamInvite(boolean accept, String from, String teamName) {
        rwLock.readLock().lock();
        try {
            long h = handle;
            if (h != 0) nativeRespondTeamInvite(h, accept, from == null ? "" : from, teamName == null ? "" : teamName);
        } finally {
            rwLock.readLock().unlock();
        }
    }

    public void adminCmd(int action, String target) {
        rwLock.readLock().lock();
        try {
            long h = handle;
            if (h != 0) nativeAdminCmd(h, action, target == null ? "" : target);
        } finally {
            rwLock.readLock().unlock();
        }
    }

    public void setPlayerAudio(String player, float vol, boolean muted) {
        rwLock.readLock().lock();
        try {
            long h = handle;
            if (h != 0) nativeSetPlayerAudio(h, player, vol, muted);
        } finally {
            rwLock.readLock().unlock();
        }
    }

    public void teamManage(int action, String target) {
        rwLock.readLock().lock();
        try {
            long h = handle;
            if (h != 0) nativeTeamManage(h, action, target == null ? "" : target);
        } finally {
            rwLock.readLock().unlock();
        }
    }

    public void requestShopSync() {
        rwLock.readLock().lock();
        try {
            long h = handle;
            if (h != 0) nativeRequestShopSync(h, 0);
        } finally {
            rwLock.readLock().unlock();
        }
    }

    public void buyShopItem(int itemId) {
        rwLock.readLock().lock();
        try {
            long h = handle;
            if (h != 0) nativeBuyShopItem(h, itemId);
        } finally {
            rwLock.readLock().unlock();
        }
    }

    public void sellShopItem(int itemId) {
        rwLock.readLock().lock();
        try {
            long h = handle;
            if (h != 0) nativeSellShopItem(h, itemId);
        } finally {
            rwLock.readLock().unlock();
        }
    }

    public int pushMicPcm(short[] pcm, boolean transmitEnabled, boolean bypassGate) {
        if (!rwLock.readLock().tryLock()) return 0;
        try {
            long h = handle;
            return h == 0 ? 0 : nativePushMicPcm(h, pcm, transmitEnabled, bypassGate);
        } finally {
            rwLock.readLock().unlock();
        }
    }

    public int mixStereoPcm(short[] stereoOut) {
        if (!rwLock.readLock().tryLock()) return 0;
        try {
            long h = handle;
            return h == 0 ? 0 : nativeMixStereoPcm(h, stereoOut);
        } finally {
            rwLock.readLock().unlock();
        }
    }

    public EngineState pollState() {
        EngineState st = new EngineState();
        String raw;
        rwLock.readLock().lock();
        try {
            long h = handle;
            if (h == 0) return st;
            raw = nativePollState(h);
        } finally {
            rwLock.readLock().unlock();
        }
        if (raw == null || raw.isEmpty()) return st;
        String[] lines = raw.split("\n");
        for (String line : lines) {
            if (line.isEmpty()) continue;
            String[] p = line.split("\\|", -1);
            if ("STATUS".equals(p[0]) && p.length >= 8) {
                st.connected = "1".equals(p[1]);
                st.isAdmin = "1".equals(p[2]);
                st.muteAll = "1".equals(p[3]);
                st.serverMuted = "1".equals(p[4]);
                st.rttMs = parseIntSafe(p[5], 0);
                st.tokenHex = p[6];
                st.lastError = p[7];
                if (p.length >= 11) {
                    st.teamMode = parseIntSafe(p[8], 0);
                    st.teamName = p[9];
                    st.teamNotice = p[10];
                }
                if (p.length >= 12) {
                    st.username = p[11];
                }
            } else if ("SPEAKER".equals(p[0]) && p.length >= 7) {
                st.speakers.add(new SpeakerInfo(
                        p[1],
                        parseIntSafe(p[2], 0),
                        parseIntSafe(p[3], 0),
                        "1".equals(p[4]),
                        parseIntSafe(p[5], 100),
                        "1".equals(p[6])
                ));
            } else if ("ONLINE".equals(p[0]) && p.length >= 6) {
                st.onlinePlayers.add(new OnlinePlayer(
                        p[1],
                        parseIntSafe(p[2], 0),
                        p[3],
                        parseIntSafe(p[4], 100),
                        "1".equals(p[5])
                ));
            } else if ("INVITE".equals(p[0]) && p.length >= 3) {
                st.invites.add(new TeamInvite(p[1], p[2]));
            } else if ("SHOP".equals(p[0]) && p.length >= 5) {
                st.shopBalance = parseLongSafe(p[1], 0);
                st.shopPage = parseIntSafe(p[2], 0);
                st.shopTotalPages = parseIntSafe(p[3], 0);
                st.shopBuying = "1".equals(p[4]);
            } else if ("SHOPITEM".equals(p[0]) && p.length >= 7) {
                st.shopItems.add(new ShopItem(
                        parseIntSafe(p[1], 0),
                        p[2],
                        p[3],
                        p[4],
                        parseIntSafe(p[5], 1),
                        parseLongSafe(p[6], 0),
                        p.length >= 8 ? parseLongSafe(p[7], 0) : 0
                ));
            } else if ("SHOPRESULT".equals(p[0]) && p.length >= 4) {
                st.shopResultOk = "1".equals(p[1]);
                st.shopResultBalance = parseLongSafe(p[2], 0);
                st.shopResult = p[3];
            }
        }
        return st;
    }

    private static int parseIntSafe(String s, int def) {
        try {
            return Integer.parseInt(s);
        } catch (Exception e) {
            return def;
        }
    }

    private static long parseLongSafe(String s, long def) {
        try {
            return Long.parseLong(s);
        } catch (Exception e) {
            return def;
        }
    }

    private static native long nativeCreate();
    private static native void nativeDestroy(long handle);
    private static native String nativePair(long handle, String host, int port, String username, String code);
    private static native String nativeConnectToken(long handle, String host, int port, String username, String tokenHex);
    private static native void nativeDisconnect(long handle);
    private static native void nativeSetRange(long handle, int range);
    private static native void nativeSetNoiseGate(long handle, float threshold);
    private static native void nativeSetNoiseCancel(long handle, boolean enabled);
    private static native void nativeSetDeafen(long handle, boolean deafened);
    private static native void nativeSetMegaphone(long handle, boolean enabled);
    private static native void nativeSetTeam(long handle, int mode, String teamName);
    private static native void nativeTeamManage(long handle, int action, String target);
    private static native void nativeSendTeamInvite(long handle, String target, String teamName);
    private static native void nativeRespondTeamInvite(long handle, boolean accept, String from, String teamName);
    private static native void nativeAdminCmd(long handle, int action, String target);
    private static native void nativeSetPlayerAudio(long handle, String player, float vol, boolean muted);
    private static native void nativeRequestShopSync(long handle, int page);
    private static native void nativeBuyShopItem(long handle, int itemId);
    private static native void nativeSellShopItem(long handle, int itemId);
    private static native int nativePushMicPcm(long handle, short[] pcm, boolean transmitEnabled, boolean bypassGate);
    private static native int nativeMixStereoPcm(long handle, short[] stereoOut);
    private static native String nativePollState(long handle);
}
