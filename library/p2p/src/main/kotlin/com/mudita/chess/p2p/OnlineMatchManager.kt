package com.mudita.chess.p2p

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import com.mudita.chess.coroutines.Dispatchers
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.serialization.json.Json
import logcat.logcat
import java.io.File
import java.util.UUID

interface OnlinePreferencesStore {
    fun getPlayerName(): String
    fun setPlayerName(name: String)
}

internal class SharedPrefsOnlineStore(context: Context) : OnlinePreferencesStore {
    private val prefs = context.getSharedPreferences("chesspp_online_prefs", Context.MODE_PRIVATE)

    override fun getPlayerName(): String =
        prefs.getString(KEY_PLAYER_NAME, null)?.takeIf { it.isNotBlank() } ?: "Player"

    override fun setPlayerName(name: String) {
        val clean = name.trim().take(20).ifEmpty { "Player" }
        prefs.edit().putString(KEY_PLAYER_NAME, clean).apply()
    }

    private companion object {
        const val KEY_PLAYER_NAME = "player_name"
    }
}

interface MatchKeepAlive {
    fun start()
    fun stop()
    fun registerNetworkCallback(onChanged: () -> Unit)
    fun unregisterNetworkCallback()
}

internal class AndroidMatchKeepAlive(private val context: Context) : MatchKeepAlive {
    private var networkCallback: ConnectivityManager.NetworkCallback? = null

    override fun start() {
        OnlineMatchService.start(context)
    }

    override fun stop() {
        OnlineMatchService.stop(context)
    }

    override fun registerNetworkCallback(onChanged: () -> Unit) {
        unregisterNetworkCallback()
        val cm = context.getSystemService(ConnectivityManager::class.java) ?: return
        val cb = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) = onChanged()
            override fun onLost(network: Network) = onChanged()
        }
        runCatching {
            cm.registerDefaultNetworkCallback(cb)
            networkCallback = cb
        }
    }

    override fun unregisterNetworkCallback() {
        val cb = networkCallback ?: return
        networkCallback = null
        val cm = context.getSystemService(ConnectivityManager::class.java) ?: return
        runCatching { cm.unregisterNetworkCallback(cb) }
    }
}

class OnlineMatchManager(
    private val keyDirProvider: () -> String,
    private val dispatchers: Dispatchers,
    private val prefsStore: OnlinePreferencesStore,
    private val keepAlive: MatchKeepAlive,
    private val transport: P2pTransport = NativeP2pTransport
) {
    private val json = Json {
        ignoreUnknownKeys = true
        encodeDefaults = false
    }

    private val scope = CoroutineScope(SupervisorJob() + dispatchers.io())
    private var pollJob: Job? = null
    @Volatile
    private var isPresenceRunning: Boolean = false

    private val _lobbyState = MutableStateFlow<OnlineLobbyState>(OnlineLobbyState.Idle)
    val lobbyState: StateFlow<OnlineLobbyState> = _lobbyState.asStateFlow()

    private val _presence = MutableStateFlow(OnlinePresence())
    val presence: StateFlow<OnlinePresence> = _presence.asStateFlow()

    private val _gameEvents = MutableSharedFlow<OnlineGameEvent>(extraBufferCapacity = 64)
    val gameEvents: SharedFlow<OnlineGameEvent> = _gameEvents.asSharedFlow()

    private val _activeMatch = MutableStateFlow<OnlineMatchInfo?>(null)
    val activeMatch: StateFlow<OnlineMatchInfo?> = _activeMatch.asStateFlow()

    private val _localEndpointId = MutableStateFlow<String?>(null)
    val localEndpointId: StateFlow<String?> = _localEndpointId.asStateFlow()

    val isNativeAvailable: Boolean
        get() = transport.isAvailable

    fun getPlayerName(): String = prefsStore.getPlayerName()

    fun setPlayerName(name: String) {
        prefsStore.setPlayerName(name)
    }

    fun ensureInitialized(): Result<String> {
        if (!transport.isAvailable) {
            return Result.failure(IllegalStateException("Iroh native library is not bundled"))
        }
        _localEndpointId.value?.let { return Result.success(it) }
        val res = transport.init(keyDirProvider())
        return if (res.startsWith("ERR:")) {
            Result.failure(IllegalStateException(res.removePrefix("ERR:")))
        } else {
            _localEndpointId.value = res
            Result.success(res)
        }
    }

    fun startPresence(status: String = "lobby") {
        val init = ensureInitialized()
        if (init.isFailure) return
        isPresenceRunning = true
        runCatching { transport.startPresence(status) }
        ensurePollingLoop()
    }

    fun setPresenceStatus(status: String) {
        if (!transport.isAvailable || !isPresenceRunning) return
        runCatching { transport.setPresenceStatus(status) }
    }

    fun stopPresence() {
        isPresenceRunning = false
        if (transport.isAvailable) {
            runCatching { transport.stopPresence() }
        }
        _presence.value = OnlinePresence()
        if (_activeMatch.value == null && _lobbyState.value is OnlineLobbyState.Idle) {
            pollJob?.cancel()
            pollJob = null
        }
    }

    fun startQuickMatch(
        clockOn: Boolean = false,
        clockMinutes: Int = 10,
        clockIncrementSec: Int = 0
    ) {
        val init = ensureInitialized()
        if (init.isFailure) {
            _lobbyState.value = OnlineLobbyState.Error(init.exceptionOrNull()?.message ?: "Init failed")
            return
        }
        startSessionServices()
        setPresenceStatus("searching")
        _activeMatch.value = null
        _lobbyState.value = OnlineLobbyState.Connecting("Connecting to Iroh network…")
        val res = transport.quickMatch(
            playerName = getPlayerName(),
            clockOn = clockOn,
            clockMinutes = clockMinutes,
            clockIncrementSec = clockIncrementSec
        )
        if (res.startsWith("ERR:")) {
            stopSessionServices()
            setPresenceStatus("lobby")
            _lobbyState.value = OnlineLobbyState.Error(res.removePrefix("ERR:"))
            return
        }
        ensurePollingLoop()
    }

    fun hostPrivateRoom(
        colorPref: OnlineColorPref = OnlineColorPref.RANDOM,
        clockOn: Boolean = false,
        clockMinutes: Int = 10,
        clockIncrementSec: Int = 0
    ) {
        val init = ensureInitialized()
        if (init.isFailure) {
            _lobbyState.value = OnlineLobbyState.Error(init.exceptionOrNull()?.message ?: "Init failed")
            return
        }
        val code = runCatching { transport.generateRoomCode() }.getOrElse { RoomCode.generate() }
        val formatted = RoomCode.format(code)
        startSessionServices()
        _activeMatch.value = null
        _lobbyState.value = OnlineLobbyState.Hosting(code = formatted, isReady = false)
        val res = transport.hostRoom(
            code = code,
            playerName = getPlayerName(),
            colorPref = colorPref.wireValue,
            clockOn = clockOn,
            clockMinutes = clockMinutes,
            clockIncrementSec = clockIncrementSec
        )
        if (res.startsWith("ERR:")) {
            stopSessionServices()
            _lobbyState.value = OnlineLobbyState.Error(res.removePrefix("ERR:"))
            return
        }
        ensurePollingLoop()
    }

    fun joinPrivateRoom(target: String) {
        if (!RoomCode.isValidJoinTarget(target)) {
            _lobbyState.value = OnlineLobbyState.Error("Enter a 6-character code or full peer ID.")
            return
        }
        val init = ensureInitialized()
        if (init.isFailure) {
            _lobbyState.value = OnlineLobbyState.Error(init.exceptionOrNull()?.message ?: "Init failed")
            return
        }
        startSessionServices()
        _activeMatch.value = null
        val displayTarget = if (RoomCode.isValidCode(target)) RoomCode.format(target) else target.trim()
        _lobbyState.value = OnlineLobbyState.Joining(target = displayTarget, message = "Connecting…")
        val res = transport.joinRoom(target = target.trim(), playerName = getPlayerName())
        if (res.startsWith("ERR:")) {
            stopSessionServices()
            _lobbyState.value = OnlineLobbyState.Error(res.removePrefix("ERR:"))
            return
        }
        ensurePollingLoop()
    }

    fun sendMove(seq: Int, lan: String, whiteMs: Long? = null, blackMs: Long? = null): Boolean =
        sendWire(
            WireOutgoing(
                type = "move",
                seq = seq,
                lan = lan,
                whiteMs = whiteMs,
                blackMs = blackMs
            )
        )

    fun sendDrawOffer(): Boolean = sendWire(WireOutgoing(type = "draw_offer"))

    fun sendDrawAccept(): Boolean = sendWire(WireOutgoing(type = "draw_accept"))

    fun sendDrawDecline(): Boolean = sendWire(WireOutgoing(type = "draw_decline"))

    fun sendResign(): Boolean = sendWire(WireOutgoing(type = "resign"))

    fun sendRematchOffer(): Boolean = sendWire(WireOutgoing(type = "rematch_offer"))

    fun sendRematchAccept(newLocalSideIsWhite: Boolean): String? {
        val newGameId = UUID.randomUUID().toString().replace("-", "")
        val accepterSide = if (newLocalSideIsWhite) "white" else "black"
        val ok = sendWire(
            WireOutgoing(
                type = "rematch_accept",
                gameId = newGameId,
                accepterSide = accepterSide
            )
        )
        if (ok) {
            _activeMatch.value = _activeMatch.value?.copy(
                gameId = newGameId,
                localSideIsWhite = newLocalSideIsWhite
            )
        }
        return newGameId.takeIf { ok }
    }

    fun sendSyncState(gameId: String, moves: List<String>, whiteMs: Long?, blackMs: Long?): Boolean =
        sendWire(
            WireOutgoing(
                type = "sync_state",
                gameId = gameId,
                moves = moves,
                whiteMs = whiteMs,
                blackMs = blackMs
            )
        )

    fun updateActiveMatchForRematch(gameId: String, localSideIsWhite: Boolean) {
        _activeMatch.value = _activeMatch.value?.copy(
            gameId = gameId,
            localSideIsWhite = localSideIsWhite
        )
    }

    fun leaveMatch() {
        if (transport.isAvailable) {
            runCatching { transport.disconnect() }
        }
        stopSessionServices()
        _activeMatch.value = null
        _lobbyState.value = OnlineLobbyState.Idle
        if (isPresenceRunning) {
            setPresenceStatus("lobby")
        } else {
            pollJob?.cancel()
            pollJob = null
        }
    }

    fun clearError() {
        if (_lobbyState.value is OnlineLobbyState.Error) {
            _lobbyState.value = OnlineLobbyState.Idle
        }
    }

    private fun sendWire(payload: WireOutgoing): Boolean {
        if (!transport.isAvailable) return false
        val encoded = json.encodeToString(WireOutgoing.serializer(), payload)
        val res = transport.sendJson(encoded)
        if (res.startsWith("ERR:")) {
            logcat { "P2P send failed: $res" }
            return false
        }
        return true
    }

    private fun startSessionServices() {
        keepAlive.start()
        keepAlive.registerNetworkCallback {
            if (transport.isAvailable) {
                runCatching { transport.networkChange() }
            }
        }
    }

    private fun stopSessionServices() {
        keepAlive.unregisterNetworkCallback()
        keepAlive.stop()
    }

    private fun ensurePollingLoop() {
        if (pollJob?.isActive == true) return
        pollJob = scope.launch {
            while (isActive) {
                val raw = try {
                    transport.pollEvent(250)
                } catch (e: Exception) {
                    logcat { "P2P poll error: $e" }
                    break
                }
                if (raw.isBlank()) continue
                handleRawEvent(raw)
            }
        }
    }

    internal fun handleRawEvent(raw: String) {
        val wire = runCatching {
            json.decodeFromString(NativeEventWire.serializer(), raw)
        }.getOrElse {
            logcat { "Unparseable native event: $raw ($it)" }
            return
        }

        when (wire.event) {
            "status" -> when (wire.state) {
                "connecting" -> {
                    if (_lobbyState.value !is OnlineLobbyState.Hosting) {
                        _lobbyState.value = OnlineLobbyState.Connecting(wire.message)
                    }
                }
                "searching" -> _lobbyState.value = OnlineLobbyState.Searching(wire.message)
                "joining", "handshaking" -> {
                    val cur = _lobbyState.value
                    if (cur is OnlineLobbyState.Joining) {
                        _lobbyState.value = cur.copy(message = wire.message)
                    } else if (cur !is OnlineLobbyState.Hosting) {
                        _lobbyState.value = OnlineLobbyState.Connecting(wire.message)
                    }
                }
                "waiting" -> {
                    val cur = _lobbyState.value
                    if (cur is OnlineLobbyState.Hosting) {
                        _lobbyState.value = cur.copy(isReady = true)
                    }
                }
            }

            "room_ready" -> {
                _lobbyState.value = OnlineLobbyState.Hosting(
                    code = wire.code,
                    endpointId = wire.endpointId,
                    isReady = true
                )
            }

            "matched" -> {
                val match = OnlineMatchInfo(
                    gameId = wire.gameId,
                    localSideIsWhite = wire.localSide.equals("white", ignoreCase = true),
                    opponentId = wire.opponentId,
                    opponentName = wire.opponentName.ifBlank { "Opponent" },
                    isHost = wire.isHost,
                    clockOn = wire.clockOn,
                    clockMinutes = wire.clockMinutes,
                    clockIncrementSec = wire.clockIncrementSec
                )
                _activeMatch.value = match
                _lobbyState.value = OnlineLobbyState.Matched(match)
                setPresenceStatus("playing")
            }

            "presence" -> {
                _presence.value = OnlinePresence(
                    online = wire.online,
                    searching = wire.searching,
                    isReady = true
                )
            }

            "move_received" -> {
                _gameEvents.tryEmit(
                    OnlineGameEvent.MoveReceived(
                        seq = wire.seq,
                        lan = wire.lan,
                        whiteMs = wire.whiteMs,
                        blackMs = wire.blackMs
                    )
                )
            }

            "move_ack" -> _gameEvents.tryEmit(OnlineGameEvent.MoveAck(wire.seq))
            "draw_offered" -> _gameEvents.tryEmit(OnlineGameEvent.DrawOffered)
            "draw_accepted" -> _gameEvents.tryEmit(OnlineGameEvent.DrawAccepted)
            "draw_declined" -> _gameEvents.tryEmit(OnlineGameEvent.DrawDeclined)
            "opponent_resigned" -> _gameEvents.tryEmit(OnlineGameEvent.OpponentResigned)
            "rematch_offered" -> _gameEvents.tryEmit(OnlineGameEvent.RematchOffered)
            "rematch_accepted" -> {
                val localIsWhite = wire.localSide.equals("white", ignoreCase = true)
                updateActiveMatchForRematch(wire.gameId, localIsWhite)
                _gameEvents.tryEmit(OnlineGameEvent.RematchAccepted(wire.gameId, localIsWhite))
            }

            "sync_state" -> {
                _gameEvents.tryEmit(
                    OnlineGameEvent.SyncState(
                        gameId = wire.gameId,
                        moves = wire.moves,
                        whiteMs = wire.whiteMs,
                        blackMs = wire.blackMs
                    )
                )
            }

            "disconnected" -> {
                stopSessionServices()
                _gameEvents.tryEmit(OnlineGameEvent.Disconnected(wire.reason))
            }

            "error" -> {
                stopSessionServices()
                _lobbyState.value = OnlineLobbyState.Error(wire.message.ifBlank { "Connection failed" })
            }
        }
    }

    companion object {
        fun defaultKeyDir(context: Context): String =
            File(context.filesDir, "iroh").absolutePath
    }
}
