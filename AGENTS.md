# Notas de versión de Cut

Cada actualización mantiene el estilo de Novedades: título breve y una frase clara por cambio, en español y orientada al usuario. Destacar funciones y correcciones relevantes; omitir arquitectura, dependencias, resultados de tests y detalles internos. Evitar promesas absolutas.

Ordenar las novedades de cada versión de mayor a menor impacto para el usuario. Dar prioridad a las correcciones que evitan perder grabaciones o audio y a las funciones principales. Dejar los ajustes menores para el final. Al añadir un cambio, revisar su posición en el conjunto. Mantener el mismo orden en GitHub y en Novedades. En la presentación, ordenar cada grupo según el cambio más importante que incluya.

El mismo changelog que se publica en GitHub se aplica en la app. Cada cambio en las notas actualiza a la vez estos tres lugares, sin dejar ninguno para después:

- La primera sección de CHANGELOG.md, que es la que usan las notas de GitHub, sin listas automáticas de commits.
- La lista de Novedades, `ITEMS` en src/native_ui/overlays.rs, con los mismos títulos y textos.
- La presentación que se abre al actualizar, `STEPS` en src/native_ui/tour.rs. Puede agrupar varios cambios en un paso, pero debe cubrir todos los de la versión.

Mantener el historial de versiones anteriores.

No añadir material de pruebas, conceptos o salidas de asistentes al repositorio. Conservar .git, .github y .cargo; assets/licenses contiene las licencias necesarias para el instalador.
