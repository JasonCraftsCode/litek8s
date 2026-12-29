# Vincular un Job de revisión con la compilación y la publicación simulada

[English](review-timeline.md) · [Exportación privada](review-export.es.md) · [Ensayo conectado](../../../bench/results/2026-12-28-spec17-connected/README.es.md)

Ejecuta el [lector cronológico](../src/environment/kvm/review_timeline.py) desde la raíz del repositorio. Guarda la respuesta original al solicitante en un directorio privado. Asigna a `REVIEW` y `REVIEW_PIN` la ruta y el SHA-256 de los bytes exactos registrado de forma independiente. Asigna a `SITE_RECORD` y `SITE_PIN` el JSON del observador del Pod correspondiente y su SHA-256. El valor `exportSha256` debe coincidir con la exportación. Usa una versión de lanzamiento de confianza y un binario Git verificado de forma independiente.

```bash
umask 077
kvm=extensions/actors/src/environment/kvm
timeline=(python3 -B "$kvm/review_timeline.py" --actors "$ACTORS_BIN"
  --git "$git_executable" --git-sha256 "$git_pin"
  --review "$REVIEW" --review-sha256 "$REVIEW_PIN"
  --site "$SITE_RECORD" --site-sha256 "$SITE_PIN")
"${timeline[@]}"
```

El resultado **D1-D2-only** vincula la revisión de la concesión, los superiores restrictivos, las aprobaciones independientes, la ejecución, el intento, el Pod, los comprobantes del modelo, el parche, la solicitud de prueba pendiente y la limpieza. Las identidades se representan mediante resúmenes deterministas. El informe excluye los identificadores originales, credenciales, código fuente, instrucciones, respuesta del modelo y texto del parche. Las exportaciones anteriores carecen de identidades de revisores y de una base Git aprobada. Esos campos quedan nulos. El lector invoca `repository-stage` para inspeccionar el cambio exacto en un repositorio desechable aislado. No concede acceso ni inicia pruebas.

Para incluir D3 y D4, usa el [ensayo emparejado](review-export.es.md) para **la misma exportación**. Asigna el JSON completo a `PAIRED_RECORD`. Proporciona el resumen aprobado del manifiesto, las claves públicas de la fuente y el supervisor registradas de forma independiente y un ejecutable OpenSSL 3 de confianza. Un resumen de seis arranques, otra compilación correcta o un ensayo sin el resumen de la exportación no sirven para completar el informe.

```bash
"${timeline[@]}" --paired "$PAIRED_RECORD" --approved "$PAIRED_PIN" \
  --source-key "$SOURCE_KEY" --supervisor-key "$SUPERVISOR_KEY" --openssl "$OPENSSL"
```

El resultado **D1-D4-synthetic** exige que el [auditor](../src/environment/kvm/audit_repository.py) verifique firmas, entradas, aprobaciones y la coherencia de los comprobantes. Compara ambas confirmaciones Git, los resúmenes de archivos, el parche y su posición con la inspección. D3 registra CPU, memoria, bytes enviados, coste y destrucción a partir del informe firmado de la máquina. D4 muestra por separado la rama y la solicitud de cambios simuladas, cada una con su aprobación, operación y comprobante conciliado. La solicitud de cambios remite al comprobante de la rama. Los cargos previstos se distinguen de los medidos.

La secuencia sigue las dependencias. El resumen del observador indica que el sitio verificó las firmas ES256. Los resúmenes por sí solos no permiten repetir esa comprobación. Los recuentos del modelo son observaciones del proveedor para el intento conectado completo. Los cargos de herramientas, el tráfico y las mediciones de recursos ausentes quedan nulos. Cuando está disponible, la muestra cubre el cgroup del Pod con el SDK y el último contador de transmisión observado en eth0. Excluye el coordinador y su enlace con el modelo. El presupuesto conectado y el límite de la fase sin red corresponden a concesiones distintas. Estos registros no establecen una factura única ni autorizan publicaciones o la cualificación de un sitio.

Exporta `ACTORS_BIN` y `OPENSSL` antes de las pruebas. Estas usan firmantes efímeros, el conector real y un informe de máquina simulado.

```sh
python3 -B extensions/actors/src/environment/kvm/test_review_timeline.py
```
