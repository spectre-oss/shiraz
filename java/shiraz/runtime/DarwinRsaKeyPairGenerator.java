// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime;

import java.math.BigInteger;
import java.security.GeneralSecurityException;
import java.security.InvalidAlgorithmParameterException;
import java.security.InvalidParameterException;
import java.security.KeyFactory;
import java.security.KeyPair;
import java.security.KeyPairGenerator;
import java.security.KeyPairGeneratorSpi;
import java.security.NoSuchAlgorithmException;
import java.security.PrivateKey;
import java.security.Provider;
import java.security.ProviderException;
import java.security.PublicKey;
import java.security.SecureRandom;
import java.security.Security;
import java.security.interfaces.RSAPrivateCrtKey;
import java.security.spec.AlgorithmParameterSpec;
import java.security.spec.PKCS8EncodedKeySpec;
import java.security.spec.RSAKeyGenParameterSpec;
import java.security.spec.RSAPublicKeySpec;

/** Native Security.framework ephemeral RSA key generation for Darwin ART hosts. */
public final class DarwinRsaKeyPairGenerator extends KeyPairGeneratorSpi {
    private int keySize = 2048;
    private BigInteger publicExponent = RSAKeyGenParameterSpec.F4;
    private KeyPairGenerator delegate;

    @Override
    public void initialize(int keysize, SecureRandom random) {
        if (keysize < 512 || keysize > 4096 || (keysize % 8) != 0) {
            throw new InvalidParameterException(
                    "RSA key size must be 512..4096 bits in multiples of eight");
        }
        this.keySize = keysize;
        this.publicExponent = RSAKeyGenParameterSpec.F4;
        this.delegate = null;
    }

    @Override
    public void initialize(AlgorithmParameterSpec params, SecureRandom random)
            throws InvalidAlgorithmParameterException {
        if (params == null) {
            initialize(2048, random);
            return;
        }
        if (!(params instanceof RSAKeyGenParameterSpec)) {
            throw new InvalidAlgorithmParameterException("RSAKeyGenParameterSpec required");
        }
        RSAKeyGenParameterSpec spec = (RSAKeyGenParameterSpec) params;
        int bits = spec.getKeysize();
        if (bits < 512 || bits > 4096 || (bits % 8) != 0) {
            throw new InvalidAlgorithmParameterException(
                    "RSA key size must be 512..4096 bits in multiples of eight");
        }
        BigInteger exp = spec.getPublicExponent();
        if (exp != null && !RSAKeyGenParameterSpec.F4.equals(exp)) {
            this.delegate = findFallbackGenerator();
            this.delegate.initialize(spec, random != null ? random : new SecureRandom());
            this.keySize = bits;
            this.publicExponent = exp;
            return;
        }
        this.keySize = bits;
        this.publicExponent = RSAKeyGenParameterSpec.F4;
        this.delegate = null;
    }

    private static KeyPairGenerator findFallbackGenerator()
            throws InvalidAlgorithmParameterException {
        for (Provider provider : Security.getProviders()) {
            String name = provider.getName();
            if ("ShirazTrust".equals(name) || "AndroidKeyStore".equals(name)) continue;
            try {
                return KeyPairGenerator.getInstance("RSA", provider);
            } catch (NoSuchAlgorithmException ignored) {
            }
        }
        throw new InvalidAlgorithmParameterException("No fallback RSA KeyPairGenerator provider");
    }

    @Override
    public KeyPair generateKeyPair() {
        if (delegate != null) return delegate.generateKeyPair();
        try {
            byte[] pkcs8 = HostTrustProvider.generateRsaPrivateKeyPkcs8(keySize);
            KeyFactory factory = KeyFactory.getInstance("RSA");
            PrivateKey privateKey = factory.generatePrivate(new PKCS8EncodedKeySpec(pkcs8));
            if (!(privateKey instanceof RSAPrivateCrtKey)) {
                throw new ProviderException("Generated RSA key missing CRT parameters");
            }
            RSAPrivateCrtKey crt = (RSAPrivateCrtKey) privateKey;
            PublicKey publicKey =
                    factory.generatePublic(
                            new RSAPublicKeySpec(crt.getModulus(), crt.getPublicExponent()));
            return new KeyPair(publicKey, privateKey);
        } catch (GeneralSecurityException failure) {
            throw new ProviderException("Cannot generate Darwin RSA key pair", failure);
        }
    }
}
