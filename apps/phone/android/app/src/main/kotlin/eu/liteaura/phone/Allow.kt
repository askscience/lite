package eu.liteaura.phone

import android.app.Activity
import android.app.KeyguardManager
import android.hardware.biometrics.BiometricManager.Authenticators.BIOMETRIC_STRONG
import android.hardware.biometrics.BiometricManager.Authenticators.DEVICE_CREDENTIAL
import android.hardware.biometrics.BiometricPrompt
import android.os.Build
import android.os.CancellationSignal
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import org.json.JSONObject
import java.math.BigInteger
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.PrivateKey
import java.security.Signature
import java.security.interfaces.ECPublicKey
import java.security.spec.ECGenParameterSpec

/**
 * A yes to something that cannot be undone on the computer. The key lives in the phone's
 * secure chip and signs only after a finger, a face or the PIN, once for each time; the
 * computer checks it (../../../../../../../../src/allow.rs).
 */
object Allow {
    private const val NAME = "lite-allow"

    /** Android 11 is the first where the PIN can open such a key. */
    val able get() = Build.VERSION.SDK_INT >= 30

    private fun store() = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    /** The public half, made the first time; null where there is no screen lock. */
    fun key(): String? = runCatching {
        if (!able) return null
        val public = store().getCertificate(NAME)?.publicKey ?: make()
        val w = (public as ECPublicKey).w
        fun side(n: BigInteger) = n.toByteArray().let { b -> ByteArray(32).also { o -> val k = minOf(32, b.size); b.copyInto(o, 32 - k, b.size - k) } }
        Base64.encodeToString(byteArrayOf(4) + side(w.affineX) + side(w.affineY), Base64.NO_WRAP)
    }.getOrNull()

    private fun make() = KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, "AndroidKeyStore").apply {
        val spec = KeyGenParameterSpec.Builder(NAME, KeyProperties.PURPOSE_SIGN)
            .setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1"))
            .setDigests(KeyProperties.DIGEST_SHA256)
            .setUserAuthenticationRequired(true)
        if (Build.VERSION.SDK_INT >= 30) spec.setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG or KeyProperties.AUTH_DEVICE_CREDENTIAL)
        initialize(spec.build())
    }.generateKeyPair().public

    fun secure(at: Activity) = at.getSystemService(KeyguardManager::class.java).isDeviceSecure

    /** Asks who holds the phone. Before Android 11 the answer comes to onActivityResult, with `code`. */
    fun who(at: Activity, title: Int, code: Int, yes: () -> Unit) {
        if (Build.VERSION.SDK_INT < 30) {
            @Suppress("DEPRECATION")
            at.getSystemService(KeyguardManager::class.java).createConfirmDeviceCredentialIntent(at.getString(title), null)?.let { at.startActivityForResult(it, code) }
            return
        }
        BiometricPrompt.Builder(at).setTitle(at.getString(title)).setAllowedAuthenticators(BIOMETRIC_STRONG or DEVICE_CREDENTIAL).build()
            .authenticate(CancellationSignal(), at.mainExecutor, object : BiometricPrompt.AuthenticationCallback() {
                override fun onAuthenticationSucceeded(r: BiometricPrompt.AuthenticationResult) = yes()
            })
    }

    /** What is signed: the same words as on the computer. */
    private fun words(ask: JSONObject) = "lite-phone allow\n${ask.getLong("ask")}\n${ask.getString("nonce")}\n${ask.getString("code")}"

    /** Asks who holds the phone, then gives the signature; `no` with the words to show. */
    fun sign(at: Activity, ask: JSONObject, yes: (String) -> Unit, no: (Int) -> Unit) {
        if (Build.VERSION.SDK_INT < 30) return no(R.string.oldPhone)
        if (!at.getSystemService(KeyguardManager::class.java).isDeviceSecure) return no(R.string.noLock)
        val s = runCatching {
            Signature.getInstance("SHA256withECDSA").apply { initSign(store().getKey(NAME, null) as PrivateKey) }
        }.getOrNull() ?: return no(R.string.badSign)
        BiometricPrompt.Builder(at)
            .setTitle(at.getString(R.string.allowTitle))
            .setDescription(ask.getString("code").take(300))
            .setAllowedAuthenticators(BIOMETRIC_STRONG or DEVICE_CREDENTIAL)
            .build()
            .authenticate(BiometricPrompt.CryptoObject(s), CancellationSignal(), at.mainExecutor, object : BiometricPrompt.AuthenticationCallback() {
                override fun onAuthenticationSucceeded(r: BiometricPrompt.AuthenticationResult) {
                    runCatching {
                        s.update(words(ask).toByteArray())
                        Base64.encodeToString(s.sign(), Base64.NO_WRAP)
                    }.onSuccess(yes).onFailure { no(R.string.badSign) }
                }
            })
    }
}
