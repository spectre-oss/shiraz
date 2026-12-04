// SPDX-License-Identifier: GPL-3.0-only
import java.io.File;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.security.*;
import java.security.spec.ECGenParameterSpec;
import java.util.Arrays;
import javax.crypto.*;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import shiraz.runtime.HostKeyStoreProvider;

public class KeyStoreSmoke {
    private static final byte[] HMAC_MESSAGE = "shiraz-hmac-msg".getBytes(StandardCharsets.UTF_8);

    public static void main(String[] args) throws Exception {
        if (args.length == 0) {
            File root = Files.createTempDirectory("shiraz-keystore-smoke-").toFile();
            try {
                File dir = new File(root, "data");
                File swap = new File(root, "swap");
                dir.mkdirs();
                swap.mkdirs();
                runCreate(dir);
                // Force full disk reload via another store path on single-VM runners (OpenJDK + ART).
                HostKeyStoreProvider.install(swap);
                runReopen(dir);
            } finally {
                deleteRecursive(root);
            }
            return;
        }
        File dir = new File(args[0]);
        dir.mkdirs();
        if (args.length > 1) {
            runReopen(dir);
        } else {
            runCreate(dir);
        }
    }

    static void runCreate(File dir) throws Exception {
        HostKeyStoreProvider.install(dir);
        KeyStore store = KeyStore.getInstance("AndroidKeyStore");
        store.load(null);

        KeyGenerator generator = KeyGenerator.getInstance("AES", "AndroidKeyStore");
        generator.init(new KeyGenParameterSpec.Builder("test", 3).setKeySize(256).build());
        SecretKey key = generator.generateKey();
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.ENCRYPT_MODE, key);
        byte[] encrypted = cipher.doFinal(new byte[]{1, 2, 3});
        Cipher decrypt = Cipher.getInstance("AES/GCM/NoPadding");
        decrypt.init(Cipher.DECRYPT_MODE, store.getKey("test", null),
            new javax.crypto.spec.GCMParameterSpec(128, cipher.getIV()));
        if (decrypt.doFinal(encrypted)[2] != 3) throw new AssertionError("roundtrip");
        try {
            generator.init(new KeyGenParameterSpec.Builder("hardware", 3).setIsStrongBoxBacked(true).build());
            throw new AssertionError("hardware accepted");
        } catch (InvalidAlgorithmParameterException expected) { }

        KeyPairGenerator rsa = KeyPairGenerator.getInstance("RSA", "AndroidKeyStore");
        rsa.initialize(new KeyGenParameterSpec.Builder("rsa", 12)
            .setKeySize(2048).setDigests("SHA-256").setSignaturePaddings("PKCS1").build());
        rsa.generateKeyPair();
        checkKeyPair(store, "rsa", "SHA256withRSA");

        KeyPairGenerator ec = KeyPairGenerator.getInstance("EC", "AndroidKeyStore");
        ec.initialize(new KeyGenParameterSpec.Builder(
                "ec", KeyProperties.PURPOSE_SIGN | KeyProperties.PURPOSE_VERIFY)
            .setAlgorithmParameterSpec(new ECGenParameterSpec("secp256r1"))
            .setDigests(KeyProperties.DIGEST_SHA256)
            .build());
        ec.generateKeyPair();
        checkKeyPair(store, "ec", "SHA256withECDSA");

        KeyGenerator hmac = KeyGenerator.getInstance("HmacSHA256", "AndroidKeyStore");
        hmac.init(new KeyGenParameterSpec.Builder("hmac", KeyProperties.PURPOSE_SIGN).build());
        SecretKey hmacKey = hmac.generateKey();
        Mac mac = Mac.getInstance("HmacSHA256");
        mac.init(hmacKey);
        Files.write(new File(dir, "hmac.tag").toPath(), mac.doFinal(HMAC_MESSAGE));

        if (store.size() != 4) throw new AssertionError("unexpected alias count: " + store.size());
        try {
            rsa.initialize(new KeyGenParameterSpec.Builder("attested", 12).setAttestationChallenge(new byte[]{1}).build());
            throw new AssertionError("attestation accepted");
        } catch (InvalidAlgorithmParameterException expected) { }
        try {
            rsa.generateKeyPair();
            throw new AssertionError("failed initialize reused key spec");
        } catch (IllegalStateException expected) { }
        try {
            ec.initialize(new KeyGenParameterSpec.Builder("bad-ec", 12).setKeySize(128).build());
            throw new AssertionError("invalid EC size accepted");
        } catch (InvalidAlgorithmParameterException expected) { }
        System.out.println("KEYSTORE_CRYPTO_OK");
    }

    static void runReopen(File dir) throws Exception {
        HostKeyStoreProvider.install(dir);
        KeyStore store = KeyStore.getInstance("AndroidKeyStore");
        store.load(null);
        if (store.getKey("test", null) == null) throw new AssertionError("lost AES key");
        checkKeyPair(store, "rsa", "SHA256withRSA");
        store.deleteEntry("rsa");
        if (store.containsAlias("rsa") || store.getCertificate("rsa") != null)
            throw new AssertionError("RSA deletion");

        checkKeyPair(store, "ec", "SHA256withECDSA");
        store.deleteEntry("ec");
        if (store.containsAlias("ec") || store.getCertificate("ec") != null)
            throw new AssertionError("EC deletion");

        Key hmacKey = store.getKey("hmac", null);
        if (hmacKey == null) throw new AssertionError("lost HMAC key");
        Mac mac = Mac.getInstance("HmacSHA256");
        mac.init(hmacKey);
        byte[] actualTag = mac.doFinal(HMAC_MESSAGE);
        byte[] expectedTag = Files.readAllBytes(new File(dir, "hmac.tag").toPath());
        if (!Arrays.equals(actualTag, expectedTag)) throw new AssertionError("HMAC tag mismatch after reload");
        store.deleteEntry("hmac");
        if (store.containsAlias("hmac") || store.getKey("hmac", null) != null)
            throw new AssertionError("HMAC deletion");

        store.deleteEntry("test");
        if (store.size() != 0) throw new AssertionError("store not empty after cleanup");
        System.out.println("KEYSTORE_RESTART_OK");
    }

    static void checkKeyPair(KeyStore store, String alias, String sigAlg) throws Exception {
        PrivateKey key = (PrivateKey) store.getKey(alias, null);
        if (key == null) throw new AssertionError("missing key " + alias);
        java.security.cert.X509Certificate certificate =
            (java.security.cert.X509Certificate) store.getCertificate(alias);
        if (certificate == null) throw new AssertionError("missing certificate " + alias);
        certificate.verify(certificate.getPublicKey());
        if (!alias.equals(store.getCertificateAlias(certificate))
                || store.getCertificateChain(alias).length != 1)
            throw new AssertionError("certificate lookup: " + alias);
        Signature signature = Signature.getInstance(sigAlg);
        signature.initSign(key);
        signature.update(new byte[]{4, 5, 6});
        byte[] signed = signature.sign();
        signature.initVerify(certificate);
        signature.update(new byte[]{4, 5, 6});
        if (!signature.verify(signed)) throw new AssertionError("signature verify: " + alias);
        if (!(store.getEntry(alias, null) instanceof KeyStore.PrivateKeyEntry))
            throw new AssertionError("private key entry: " + alias);
    }

    private static void deleteRecursive(File node) {
        if (!node.exists()) return;
        File[] children = node.listFiles();
        if (children != null) {
            for (File child : children) deleteRecursive(child);
        }
        node.delete();
    }
}
