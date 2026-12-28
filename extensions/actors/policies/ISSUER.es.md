# Complementar mTLS privado con credenciales del emisor

[English](ISSUER.md) · [Inscripción del directorio](GOVERNANCE.es.md) · [Ejemplo de registro](issuer.example.json) · [Prueba de Rauthy](../trials/identity/README.es.md) · [TLS híbrido](TLS.es.md)

Usa la opción `issuer` para un inquilino nuevo de tipo `management` con [directorio local](directory.example.json). Copia el objeto del ejemplo en esa opción. Sustituye los nombres y las audiencias por los valores revisados de tu instalación. El registro fija la configuración. El reinicio falla si se modifica o elimina.

Separa la obtención de credenciales de la autorización de los actores. Para las personas, registra un cliente público con código de autorización y PKCE. Permite únicamente los recursos de la API y MCP en ese cliente. Deja vacía la audiencia predeterminada. Usa otro cliente para Kubernetes. Verifica en el emisor y en el clúster que ninguna credencial puede cruzar este límite, incluso mediante otro método de autenticación del clúster. La lista de recursos declarada por el operador no basta para demostrarlo. Esta interfaz desactiva el inicio de sesión por intermediario, el intercambio de tokens, los tokens de servicio y los algoritmos de firma no admitidos.

Cada llamada de un solicitante o revisor requiere tanto su certificado registrado como un token de acceso firmado de tipo `at+jwt` o `application/at+jwt` en `Authorization: Bearer`. El sujeto verificado del emisor debe corresponder a la misma persona, inquilino y función que el certificado. Ni el correo ni los grupos declarados en el token otorgan permisos. La API y MCP requieren tokens distintos con una sola audiencia, incluso para iniciar MCP. Usa `actors.read` para consultar, `actors.propose` para previsualizar y proponer y `actors.review` para revisar. El revisor también necesita el `acr` configurado, el método `webauthn` y un `auth_time` de hace menos de 300 segundos. Siguen vigentes los requisitos locales de verificación, independencia y revisión. Las credenciales de operador, propietario, recuperación y auditoría mantienen sus certificados mTLS independientes.

Si el proveedor restringe los signos de puntuación en los ámbitos, configura `scopeFormat` como `colon` en el registro. Este formato selecciona `actors:read`, `actors:propose` y `actors:review` y admite el ámbito estándar `groups`. Los grupos declarados en el token siguen sin otorgar permisos. El valor predeterminado es `dot`. La verificación rechaza un token que combine ambos formatos.

## Publicar una instantánea completa

Un componente de confianza de la instalación obtiene el JWKS público vigente del emisor y la lista completa y autorizada de inscripciones. Autentica la fuente de forma independiente. Sustituye `snapshotFile` de forma atómica en un directorio reservado al operador. La ruta es relativa a la configuración del coordinador. No incluyas claves privadas, tokens de acceso ni secretos de clientes. El ejemplo usa valores de muestra para las claves y las marcas de tiempo Unix.

```json
{
  "issuer": "https://identity.example/auth/v1",
  "tenant": "north",
  "revision": 1,
  "observedAt": 1900000000,
  "jwks": {"keys": []},
  "members": [
    {"subject":"issuer-sub-1","actor":"user/customer","role":"requester","groups":["group/assistants"],"validSince":1899999900},
    {"subject":"issuer-sub-2","actor":"user/reviewer","role":"reviewer","groups":[],"validSince":1899999900}
  ]
}
```

Incluye las claves públicas reales de verificación. Aumenta la revisión en cada actualización, incluso si rotan las claves. Mantén `validSince` estable hasta que un cambio requiera revocar tokens anteriores. Omite los accesos suspendidos. El acceso de grupo requiere tanto la pertenencia en el emisor como una ruta local revisada. El servicio consulta el archivo al arrancar y en las llamadas protegidas. Cambiar los miembros cancela el trabajo sin emitir, retira las propuestas pendientes e invalida las aprobaciones anteriores del inquilino. Renovar solo las claves conserva la pertenencia. Una revisión repetida con otro contenido, una versión anterior o una observación vencida bloquean el acceso dependiente. Ambos plazos deben estar entre 1 y 300 segundos.

La verificación previa comprueba el archivo vigente, la separación de audiencias, las funciones y la vigencia. Ejecuta las pruebas locales con dos inquilinos y tokens firmados de prueba mediante `dev/cargo test --locked --manifest-path extensions/actors/Cargo.toml --test tenants`. Evalúan el servidor de recursos. Cada instalación gestiona el inicio de sesión en el emisor, el descubrimiento automático y la publicación de instantáneas de confianza. Valida por separado el proveedor real y el clúster antes de habilitar el inicio de sesión compartido.
