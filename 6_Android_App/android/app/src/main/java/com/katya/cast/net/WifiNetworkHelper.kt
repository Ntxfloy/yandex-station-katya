package com.katya.cast.net

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.os.ParcelFileDescriptor
import android.util.Log
import com.katya.cast.core.Katya
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONArray
import org.json.JSONObject
import java.net.Inet4Address
import java.net.NetworkInterface

data class WifiState(
    val connected: Boolean = false,
    val ip: String = "",
    val prefix: Int = 0,
    val vpnActive: Boolean = false,
    /** Другие LAN-интерфейсы (например, точка доступа телефона) в виде "ip/prefix". */
    val extraInterfaces: List<String> = emptyList(),
) {
    val hasAnyLan: Boolean get() = connected || extraInterfaces.isNotEmpty()
}

/**
 * Следит за Wi-Fi через ConnectivityManager:
 *  * передаёт в Rust локальный IPv4 + prefixLength (для discovery) и другие LAN-интерфейсы;
 *  * привязывает процесс к Wi-Fi (`bindProcessToNetwork`) — HTTP/скан из Rust идут через Wi-Fi даже
 *    при включённом мобильном интернете и Wi-Fi «без доступа к Интернету»;
 *  * явно привязывает raw fd UDP-сокета Rust к Wi-Fi `Network` (`ParcelFileDescriptor.fromFd` делает
 *    дубликат — закрываем только его, оригинальный сокет остаётся жить в Rust);
 *  * при смене/потере Wi-Fi сообщает ядру -> тот сам запускает переобнаружение Станции;
 *  * предупреждает об активном VPN (в этом случае привязки не делаются, чтобы не сломать LAN-bypass VPN).
 */
class WifiNetworkHelper(context: Context) {
    private val cm = context.applicationContext.getSystemService(ConnectivityManager::class.java)
    private val lock = Any()
    private val wifiNetworks = LinkedHashMap<Network, LinkProperties?>()

    private val _state = MutableStateFlow(WifiState())
    val state: StateFlow<WifiState> = _state.asStateFlow()

    @Volatile
    var wifiNetwork: Network? = null
        private set

    private var processBoundTo: Network? = null
    private var socketBoundTo: Network? = null
    private var lastPushed = ""
    private var started = false

    private val wifiCallback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            synchronized(lock) { wifiNetworks[network] = cm?.getLinkProperties(network) }
            refresh()
        }

        override fun onLinkPropertiesChanged(network: Network, linkProperties: LinkProperties) {
            synchronized(lock) { wifiNetworks[network] = linkProperties }
            refresh()
        }

        override fun onLost(network: Network) {
            synchronized(lock) { wifiNetworks.remove(network) }
            refresh()
        }
    }

    private val defaultCallback = object : ConnectivityManager.NetworkCallback() {
        override fun onCapabilitiesChanged(network: Network, networkCapabilities: NetworkCapabilities) {
            refresh()
        }

        override fun onLost(network: Network) {
            refresh()
        }
    }

    fun start() {
        if (started) return
        started = true
        val cm = cm ?: return
        try {
            val req = NetworkRequest.Builder()
                .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
                .removeCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                .build()
            cm.registerNetworkCallback(req, wifiCallback)
        } catch (e: Exception) {
            Log.w(TAG, "registerNetworkCallback(wifi) failed", e)
        }
        try {
            cm.registerDefaultNetworkCallback(defaultCallback)
        } catch (e: Exception) {
            Log.w(TAG, "registerDefaultNetworkCallback failed", e)
        }
        refresh()
    }

    private fun isVpnActive(): Boolean = try {
        val cm = cm ?: return false
        val active = cm.activeNetwork
        active != null && cm.getNetworkCapabilities(active)?.hasTransport(NetworkCapabilities.TRANSPORT_VPN) == true
    } catch (e: Exception) {
        false
    }

    /** Пересчитать состояние и сообщить ядру. Потокобезопасно (вызывается из ConnectivityThread). */
    @Synchronized
    fun refresh() {
        val cm = cm
        val (net, lp) = synchronized(lock) {
            val e = wifiNetworks.entries.lastOrNull()
            if (e == null) Pair<Network?, LinkProperties?>(null, null) else Pair(e.key, e.value ?: cm?.getLinkProperties(e.key))
        }
        wifiNetwork = net
        val v4 = lp?.linkAddresses?.firstOrNull { it.address is Inet4Address && !it.address.isLoopbackAddress }
        val wifiIp = (v4?.address as? Inet4Address)?.hostAddress ?: ""
        val prefix = v4?.prefixLength ?: 0
        val vpn = isVpnActive()

        if (cm != null) {
            // Весь процесс (включая Rust-сокеты HTTP/скана) -> Wi-Fi. При VPN не трогаем маршрутизацию.
            val wantProcess = if (vpn) null else net
            if (wantProcess != processBoundTo) {
                try {
                    cm.bindProcessToNetwork(wantProcess)
                    processBoundTo = wantProcess
                } catch (e: Exception) {
                    Log.w(TAG, "bindProcessToNetwork failed", e)
                }
            }
            // Явная привязка UDP-сокета стрима к Wi-Fi Network
            val wantSocket = if (vpn) null else net
            if (wantSocket != socketBoundTo && Katya.ready) {
                val fd = Katya.recreateSocket() // старая привязка к ушедшей сети недействительна
                if (wantSocket != null) bindRustSocket(wantSocket, fd)
                socketBoundTo = wantSocket
            }
        }

        val extras = collectLanInterfaces(exclude = wifiIp)
        val list = JSONArray()
        if (wifiIp.isNotEmpty()) list.put(JSONObject().put("ip", wifiIp).put("prefix", prefix))
        extras.forEach { (ip, p) -> list.put(JSONObject().put("ip", ip).put("prefix", p)) }
        val wifiConnected = net != null && wifiIp.isNotEmpty()
        val key = "$list|$wifiConnected"
        if (key != lastPushed) {
            lastPushed = key
            Katya.setNetwork(list.toString(), wifiConnected)
        }
        _state.value = WifiState(
            connected = wifiConnected,
            ip = wifiIp,
            prefix = prefix,
            vpnActive = vpn,
            extraInterfaces = extras.map { "${it.first}/${it.second}" },
        )
    }

    /** Привязать текущий UDP-сокет ядра к Wi-Fi (вызывается и перед стартом стрима). */
    @Synchronized
    fun bindStreamSocketNow() {
        val net = wifiNetwork ?: return
        if (isVpnActive()) return
        bindRustSocket(net, Katya.socketFd())
        socketBoundTo = net
    }

    private fun bindRustSocket(network: Network, fd: Int) {
        if (fd < 0) return
        try {
            // fromFd() делает dup(): закрываем ТОЛЬКО дубликат, SO_MARK применяется к общему сокету
            ParcelFileDescriptor.fromFd(fd).use { pfd -> network.bindSocket(pfd.fileDescriptor) }
            Log.i(TAG, "UDP-сокет fd=$fd привязан к Wi-Fi $network")
        } catch (e: Exception) {
            Log.w(TAG, "bindSocket(fd=$fd) failed", e)
        }
    }

    /** Прочие локальные сети (точка доступа, USB/Ethernet), без мобильных и VPN-интерфейсов. */
    private fun collectLanInterfaces(exclude: String): List<Pair<String, Int>> {
        val out = mutableListOf<Pair<String, Int>>()
        try {
            val ifs = NetworkInterface.getNetworkInterfaces() ?: return out
            for (ni in ifs) {
                val name = ni.name?.lowercase() ?: continue
                if (!ni.isUp || ni.isLoopback) continue
                if (LAN_PREFIXES.none { name.startsWith(it) }) continue
                for (ia in ni.interfaceAddresses) {
                    val a = ia.address as? Inet4Address ?: continue
                    if (!a.isSiteLocalAddress) continue
                    val ip = a.hostAddress ?: continue
                    if (ip == exclude) continue
                    out += ip to ia.networkPrefixLength.toInt()
                }
            }
        } catch (e: Exception) {
            Log.w(TAG, "NetworkInterface enumeration failed", e)
        }
        return out.distinct().take(4)
    }

    companion object {
        private const val TAG = "KatyaWifi"
        private val LAN_PREFIXES = listOf("wlan", "swlan", "ap", "softap", "wifi", "eth", "rndis", "usb", "bt-pan", "mlan")
    }
}
