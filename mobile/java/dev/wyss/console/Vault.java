package dev.wyss.console;

import android.content.Context;
import android.content.SharedPreferences;
import android.os.Build;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Base64;
import java.nio.charset.StandardCharsets;
import java.security.KeyStore;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/** This phone's key, sealed by the Android Keystore: it opens only just after a fingerprint or PIN. */
final class Vault {
    private static final String ALIAS = "phone", BOX = "key";
    private static final int SECONDS = 30;
    private final SharedPreferences store;

    Vault(Context context) { store = context.getSharedPreferences("vault", Context.MODE_PRIVATE); }

    private static KeyStore keys() throws Exception {
        KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
        keys.load(null);
        return keys;
    }

    /** The key, made the first time. Fails when the unlock is too old or the sealing key is gone. */
    String open() throws Exception {
        String box = store.getString(BOX, null);
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        if (box != null) {
            byte[] bytes = Base64.decode(box, Base64.NO_WRAP);
            cipher.init(Cipher.DECRYPT_MODE, (SecretKey) keys().getKey(ALIAS, null), new GCMParameterSpec(128, bytes, 0, 12));
            return new String(cipher.doFinal(bytes, 12, bytes.length - 12), StandardCharsets.UTF_8);
        }
        KeyGenParameterSpec.Builder spec = new KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setUserAuthenticationRequired(true);
        if (Build.VERSION.SDK_INT >= 30) {
            spec.setUserAuthenticationParameters(SECONDS, KeyProperties.AUTH_BIOMETRIC_STRONG | KeyProperties.AUTH_DEVICE_CREDENTIAL);
        } else {
            spec.setUserAuthenticationValidityDurationSeconds(SECONDS);
        }
        KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
        generator.init(spec.build());
        cipher.init(Cipher.ENCRYPT_MODE, generator.generateKey());
        String key = Link.newKey();
        byte[] sealed = cipher.doFinal(key.getBytes(StandardCharsets.UTF_8)), iv = cipher.getIV();
        byte[] bytes = new byte[iv.length + sealed.length];
        System.arraycopy(iv, 0, bytes, 0, iv.length);
        System.arraycopy(sealed, 0, bytes, iv.length, sealed.length);
        if (!store.edit().putString(BOX, Base64.encodeToString(bytes, Base64.NO_WRAP)).commit()) throw new IllegalStateException("not saved");
        return key;
    }

    /** Removing the screen lock destroys the sealing key: the computers have to be linked again. */
    void reset() throws Exception {
        store.edit().clear().commit();
        keys().deleteEntry(ALIAS);
    }
}
