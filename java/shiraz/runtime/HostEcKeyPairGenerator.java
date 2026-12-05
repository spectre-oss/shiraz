// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime;

import android.security.keystore.KeyGenParameterSpec;
import java.security.*;
import java.security.cert.Certificate;
import java.security.spec.AlgorithmParameterSpec;
import java.security.spec.ECGenParameterSpec;
import java.util.Locale;

/** Exportable app-private EC keys, with ordinary self-signed certificates.
 * No hardware-backed protection, attestation, or Android authorization enforcement. */
public final class HostEcKeyPairGenerator extends KeyPairGeneratorSpi {
    // ecdsa-with-SHA256 (1.2.840.10045.4.3.2), without NULL parameters per RFC 5758.
    private static final byte[] SHA256_WITH_ECDSA_OID =
        new byte[]{6, 8, 42, (byte) 134, 72, (byte) 206, 61, 4, 3, 2};

    private KeyGenParameterSpec spec;
    private KeyPairGenerator delegate;

    @Override public void initialize(int size, SecureRandom random) {
        throw new InvalidParameterException("KeyGenParameterSpec required");
    }

    @Override public void initialize(AlgorithmParameterSpec parameters, SecureRandom random)
            throws InvalidAlgorithmParameterException {
        spec = null;
        delegate = null;
        KeyGenParameterSpec next = HostKeyStoreProvider.requireSoftwareSpec(parameters);
        String curve = resolveCurve(next);
        try {
            for (Provider provider : Security.getProviders()) {
                if (provider.getName().equals("AndroidKeyStore")) continue;
                try {
                    delegate = KeyPairGenerator.getInstance("EC", provider);
                    break;
                } catch (NoSuchAlgorithmException ignored) { }
            }
            if (delegate == null) throw new NoSuchAlgorithmException("No software EC generator");
            delegate.initialize(new ECGenParameterSpec(curve), random == null ? new SecureRandom() : random);
            spec = next;
        } catch (GeneralSecurityException failure) {
            delegate = null;
            throw new InvalidAlgorithmParameterException("Cannot initialize software EC generator", failure);
        }
    }

    @Override public KeyPair generateKeyPair() {
        if (spec == null) throw new IllegalStateException("Generator not initialized");
        try {
            KeyPair pair = delegate.generateKeyPair();
            Certificate certificate = HostKeyStoreProvider.selfSignedCertificate(
                pair, spec, "SHA256withECDSA", SHA256_WITH_ECDSA_OID);
            HostKeyStoreProvider.savePair(spec.getKeystoreAlias(), pair.getPrivate(), certificate);
            return pair;
        } catch (GeneralSecurityException failure) {
            throw new ProviderException("Cannot generate software EC key", failure);
        }
    }

    private static String resolveCurve(KeyGenParameterSpec next)
            throws InvalidAlgorithmParameterException {
        AlgorithmParameterSpec algorithm = next.getAlgorithmParameterSpec();
        String curve = null;
        int curveBits = -1;
        if (algorithm != null) {
            if (!(algorithm instanceof ECGenParameterSpec))
                throw new InvalidAlgorithmParameterException("ECGenParameterSpec required");
            String raw = ((ECGenParameterSpec) algorithm).getName();
            if (raw == null) throw new InvalidAlgorithmParameterException("Unsupported EC curve");
            String lower = raw.toLowerCase(Locale.US);
            if ("secp256r1".equals(lower) || "prime256v1".equals(lower)
                    || "p-256".equals(lower) || "nistp256".equals(lower)) {
                curve = "secp256r1";
                curveBits = 256;
            } else if ("secp384r1".equals(lower) || "p-384".equals(lower)
                    || "nistp384".equals(lower)) {
                curve = "secp384r1";
                curveBits = 384;
            } else if ("secp521r1".equals(lower) || "p-521".equals(lower)
                    || "nistp521".equals(lower)) {
                curve = "secp521r1";
                curveBits = 521;
            } else {
                throw new InvalidAlgorithmParameterException("Unsupported EC curve: " + raw);
            }
        }
        int size = next.getKeySize();
        if (curve != null) {
            if (size != -1 && size != curveBits)
                throw new InvalidAlgorithmParameterException("Conflicting EC key sizes");
            return curve;
        }
        if (size == -1 || size == 256) return "secp256r1";
        if (size == 384) return "secp384r1";
        if (size == 521) return "secp521r1";
        throw new InvalidAlgorithmParameterException("Unsupported EC key size: " + size);
    }
}
