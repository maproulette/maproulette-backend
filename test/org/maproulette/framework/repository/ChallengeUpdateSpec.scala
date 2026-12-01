package org.maproulette.framework.repository

import anorm._
import anorm.SqlParser._
import org.maproulette.framework.model.{Challenge, User}
import org.maproulette.framework.util.FrameworkHelper
import play.api.Application
import play.api.db.Database
import play.api.libs.json.Json

class ChallengeUpdateSpec(implicit val application: Application) extends FrameworkHelper {
  val db: Database = this.application.injector.instanceOf(classOf[Database])

  override implicit val projectTestName: String = "ChallengeUpdateSpecProject"

  private def statusColumns(challenge: Challenge): (Option[Int], Option[String], Option[String]) =
    db.withConnection { implicit c =>
      SQL"""SELECT status, status_message, data_origin_date::date::text AS origin
            FROM challenges WHERE id = ${challenge.id}"""
        .as(
          (get[Option[Int]]("status") ~ get[Option[String]]("status_message") ~
            get[Option[String]]("origin")).map(flatten).single
        )
    }

  "ChallengeDAL.update" should {
    "leave status, statusMessage and dataOriginDate alone when the update doesn't name them" in {
      val challenge = this.createChallengeStructure("UpdateKeepsStatus", this.defaultProject.id, 0)
      db.withConnection { implicit c =>
        SQL"""UPDATE challenges SET status = NULL, status_message = NULL, data_origin_date = NULL
              WHERE id = ${challenge.id}""".executeUpdate()
      }

      this.challengeDAL.update(Json.obj("description" -> "changed"), User.superUser)(challenge.id)

      this.statusColumns(challenge) mustEqual ((None, None, None))
      db.withConnection { implicit c =>
        SQL"SELECT description FROM challenges WHERE id = ${challenge.id}"
          .as(str(1).single) mustEqual "changed"
      }
    }

    "write status, statusMessage and dataOriginDate when the update names them" in {
      val challenge = this.createChallengeStructure("UpdateSetsStatus", this.defaultProject.id, 0)

      this.challengeDAL.update(
        Json.obj(
          "status"         -> Challenge.STATUS_FAILED,
          "statusMessage"  -> "it broke",
          "dataOriginDate" -> "2026-01-02T12:00:00Z"
        ),
        User.superUser
      )(challenge.id)

      this.statusColumns(challenge) mustEqual
        ((Some(Challenge.STATUS_FAILED), Some("it broke"), Some("2026-01-02")))
    }
  }
}
