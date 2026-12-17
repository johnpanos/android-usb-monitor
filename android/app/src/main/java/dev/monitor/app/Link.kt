package dev.monitor.app

import android.content.Context
import android.net.LocalServerSocket
import android.net.LocalSocket
import android.os.ParcelFileDescriptor
import android.os.Process
import android.util.Log
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.edit
import java.io.DataInputStream
import java.io.IOException
import java.math.BigInteger
import java.security.MessageDigest
import java.security.SecureRandom
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec
import kotlin.concurrent.thread

/** NEEDED: not paired yet. OPENING: asked the PC to show a pattern. */
enum class Pairing { NONE, NEEDED, OPENING, DRAW, CHECKING, CANCELLED }

const val PATTERN_DOTS = 6

/** Accepts the PC's connection and makes sure it is the paired PC. host/src/auth.rs describes the exchange. */
object PcLink {
    var pairing by mutableStateOf(Pairing.NONE); private set
    /** The last pattern did not match. */
    var wrong by mutableStateOf(false); private set

    private lateinit var keys: android.content.SharedPreferences
    private var device: ByteArray = ByteArray(0)
    @Volatile private var name = ""
    @Volatile private var session: Session? = null

    /** Safe to call again: only the first call starts listening. */
    @Synchronized fun start(context: Context, deviceName: String) {
        name = deviceName
        if (device.isNotEmpty()) return
        keys = context.applicationContext.getSharedPreferences("pairing", Context.MODE_PRIVATE)
        device = keys.getString("device", null)?.unhex() ?: random(16).also { keys.edit(commit = true) { putString("device", it.hex()) } }
        thread(name = "accept", isDaemon = true) {
            while (true) {
                // Fails while another app holds the name. It cannot do more than that: the PC would not accept it.
                try { LocalServerSocket("monitor").let { s -> while (true) { val c = s.accept(); thread(isDaemon = true) { serve(c) } } } }
                catch (e: IOException) { Log.w("monitor", "listening: $e"); Thread.sleep(2000) }
            }
        }
    }

    fun hasPairedPc() = keys.all.keys.any { it != "device" }
    fun forgetAll() { keys.edit(commit = true) { keys.all.keys.filter { it != "device" }.forEach { remove(it) } }; Native.leave() }

    // Called by the pairing screen
    fun begin() { val s = session ?: return; wrong = false; pairing = Pairing.OPENING; io { s.send(START) } }
    fun draw(pattern: ByteArray) { val s = session ?: return; pairing = Pairing.CHECKING; io { s.share(pattern) } }
    fun cancel() { val s = session ?: return; wrong = false; pairing = Pairing.CANCELLED; io { s.send(CANCEL) } }
    private fun io(f: () -> Unit) { thread { try { f() } catch (e: IOException) { Log.i("monitor", "pairing: $e") } } }

    private fun serve(c: LocalSocket) {
        val s = Session(c)
        try {
            // USB connections come from adb, which runs as the shell user. Other apps on this device cannot.
            val uid = c.peerCredentials.uid
            if (uid != Process.SHELL_UID && uid != Process.ROOT_UID) { Log.w("monitor", "refused a connection from app $uid"); return }
            c.soTimeout = 10_000
            if (!s.run()) return
            c.soTimeout = 0
            Native.serve(ParcelFileDescriptor.dup(c.fileDescriptor).detachFd())
        } catch (e: Exception) { Log.i("monitor", "connection: $e") } finally {
            synchronized(this) { if (session === s) { session = null; pairing = Pairing.NONE; wrong = false } }
            c.close()
        }
    }

    private class Session(val c: LocalSocket) {
        val input = DataInputStream(c.inputStream)
        var t = ByteArray(0)
        var mine: BigInteger = BigInteger.ONE
        var g: BigInteger = BigInteger.ONE
        var key = ByteArray(0)

        @Synchronized fun send(type: Int, p: ByteArray = ByteArray(0)) = c.outputStream.write(byteArrayOf(type.toByte(), p.size.toByte(), (p.size shr 8).toByte()) + p)
        fun recv(): Pair<Int, ByteArray> {
            val type = input.readUnsignedByte(); val n = input.readUnsignedByte() or (input.readUnsignedByte() shl 8)
            if (n > 1024) throw IOException("message too long")
            return type to ByteArray(n).also { input.readFully(it) }
        }

        /** True once the PC has proved itself. */
        fun run(): Boolean {
            val (type, hello) = recv()
            if (type != PC || hello.size != 52 || !hello.copyOf(4).contentEquals("MON2".toByteArray())) throw IOException("not a monitor host, or an older one")
            val pc = hello.copyOfRange(4, 20).hex()
            val saved = keys.getString(pc, null)?.unhex()
            val mineHello = byteArrayOf(if (saved != null) 1 else 0) + device + random(32) + name.toByteArray()
            t = hello + mineHello
            send(DEVICE, mineHello)
            var m = recv()
            if (m.first == PC_PROOF && saved != null) {
                if (MessageDigest.isEqual(m.second, mac(saved, "pc".toByteArray(), t))) { send(DEVICE_PROOF, mac(saved, "device".toByteArray(), t)); m = recv(); if (m.first == OK) return true }
                else { send(PAIR); m = recv() }
            }
            if (m.first != PAIR) throw IOException("unexpected message ${m.first}")
            c.soTimeout = 0   // from here on it waits for the user
            synchronized(PcLink) { session = this; wrong = false; pairing = Pairing.NEEDED }
            while (true) {
                val (kind, p) = recv()
                when (kind) {
                    SHOWN -> if (pairing != Pairing.CANCELLED) pairing = Pairing.DRAW
                    PC_SHARE -> {
                        val a = BigInteger(1, p)
                        if (p.size != 256 || a <= BigInteger.ONE || a >= P - BigInteger.ONE) throw IOException("invalid key share")
                        key = sha(t, p, pad(g.modPow(mine, P)), pad(a.modPow(mine, P)))
                        send(CHECK, mac(key, "device".toByteArray()))
                    }
                    WRONG -> wrong = true
                    CANCEL -> { wrong = false; pairing = Pairing.CANCELLED }
                    OK -> {
                        if (key.isEmpty() || !MessageDigest.isEqual(p, mac(key, "pc".toByteArray()))) throw IOException("the PC did not prove itself")
                        keys.edit(commit = true) { putString(pc, mac(key, "key".toByteArray()).hex()) }
                        return true
                    }
                }
            }
        }
        fun share(pattern: ByteArray) {
            val seed = (0..8).map { sha(byteArrayOf(it.toByte()), "monitor pair".toByteArray(), t, pattern) }.reduce { a, b -> a + b }
            g = BigInteger(1, seed).modPow(BigInteger.TWO, P); mine = BigInteger(1, random(32))
            send(DEVICE_SHARE, pad(g.modPow(mine, P)))
        }
    }

    private const val PC = 1; private const val DEVICE = 2; private const val PC_PROOF = 3; private const val PAIR = 4; private const val DEVICE_PROOF = 5; private const val OK = 6
    private const val START = 7; private const val SHOWN = 8; private const val DEVICE_SHARE = 9; private const val PC_SHARE = 10; private const val CHECK = 11; private const val WRONG = 12; private const val CANCEL = 13

    private fun random(n: Int) = ByteArray(n).also { SecureRandom().nextBytes(it) }
    private fun sha(vararg p: ByteArray): ByteArray = MessageDigest.getInstance("SHA-256").run { p.forEach { update(it) }; digest() }
    private fun mac(k: ByteArray, vararg p: ByteArray): ByteArray = Mac.getInstance("HmacSHA256").run { init(SecretKeySpec(k, "HmacSHA256")); p.forEach { update(it) }; doFinal() }
    private fun pad(n: BigInteger) = n.toByteArray().let { b -> ByteArray(256).also { o -> val l = minOf(b.size, 256); b.copyInto(o, 256 - l, b.size - l) } }
    private fun ByteArray.hex() = joinToString("") { "%02x".format(it) }
    private fun String.unhex() = chunked(2).map { it.toInt(16).toByte() }.toByteArray()

    /** The 2048-bit group from RFC 3526. */
    private val P = BigInteger("FFFFFFFFFFFFFFFFC90FDAA22168C234C4C6628B80DC1CD129024E088A67CC74020BBEA63B139B22514A08798E3404DDEF9519B3CD3A431B302B0A6DF25F14374FE1356D6D51C245E485B576625E7EC6F44C42E9A637ED6B0BFF5CB6F406B7EDEE386BFB5A899FA5AE9F24117C4B1FE649286651ECE45B3DC2007CB8A163BF0598DA48361C55D39A69163FA8FD24CF5F83655D23DCA3AD961C62F356208552BB9ED529077096966D670C354E4ABC9804F1746C08CA18217C32905E462E36CE3BE39E772C180E86039B2783A2EC07A28FB5C55DF06F4C52C9DE2BCBF6955817183995497CEA956AE515D2261898FA051015728E5A8AACAA68FFFFFFFFFFFFFFFF", 16)
}
